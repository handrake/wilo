use std::collections::{HashMap, HashSet};

use crate::ast::{FloatWidth, IntWidth, Pattern, PrimType};
use crate::span::{CompileError, Span, Spanned};
use crate::types::{Constraint, Type};

use super::{CtorKind, TypeChecker, TypedPattern, TypedPatternKind, subst_type};

impl TypeChecker {
    pub(super) fn finalize_pattern(&mut self, pat: &mut TypedPattern) {
        pat.ty = self.resolve_deep(&pat.ty);
        match &mut pat.kind {
            TypedPatternKind::Wildcard
            | TypedPatternKind::Var(_)
            | TypedPatternKind::IntLit(_)
            | TypedPatternKind::FloatLit(_)
            | TypedPatternKind::BoolLit(_)
            | TypedPatternKind::CharLit(_)
            | TypedPatternKind::StrLit(_)
            | TypedPatternKind::NilLit => {}
            TypedPatternKind::Tuple(sub) => {
                for p in sub.iter_mut() {
                    self.finalize_pattern(p);
                }
            }
            TypedPatternKind::Record {
                type_args, args, ..
            }
            | TypedPatternKind::Variant {
                type_args, args, ..
            } => {
                for ta in type_args.iter_mut() {
                    *ta = self.resolve_deep(ta);
                }
                for p in args.iter_mut() {
                    self.finalize_pattern(p);
                }
            }
        }
    }

    pub(super) fn check_pattern(
        &mut self,
        pat: &Spanned<Pattern>,
        expected_ty: &Type,
        bindings: &mut HashMap<String, Type>,
    ) -> Result<TypedPattern, CompileError> {
        let span = pat.span;
        match &pat.node {
            Pattern::Wildcard => Ok(TypedPattern {
                kind: TypedPatternKind::Wildcard,
                ty: expected_ty.clone(),
                span,
            }),
            Pattern::Var(name) => {
                if bindings.contains_key(name) {
                    return Err(CompileError::new(
                        "type",
                        format!("duplicate pattern binding `{name}` in `match` arm"),
                        span,
                    ));
                }
                bindings.insert(name.clone(), expected_ty.clone());
                Ok(TypedPattern {
                    kind: TypedPatternKind::Var(name.clone()),
                    ty: expected_ty.clone(),
                    span,
                })
            }
            Pattern::IntLit(v, width) => {
                let lit_ty = match width {
                    Some(IntWidth::I32) => Type::Prim(PrimType::I32),
                    Some(IntWidth::I64) => Type::Prim(PrimType::I64),
                    None => self.fresh_ty(Constraint::INT),
                };
                self.unify(expected_ty, &lit_ty, span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::IntLit(*v),
                    ty: expected_ty.clone(),
                    span,
                })
            }
            Pattern::FloatLit(v, width) => {
                let lit_ty = match width {
                    Some(FloatWidth::F32) => Type::Prim(PrimType::F32),
                    Some(FloatWidth::F64) => Type::Prim(PrimType::F64),
                    None => self.fresh_ty(Constraint::FLOAT),
                };
                self.unify(expected_ty, &lit_ty, span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::FloatLit(*v),
                    ty: expected_ty.clone(),
                    span,
                })
            }
            Pattern::BoolLit(b) => {
                self.unify(expected_ty, &Type::Prim(PrimType::Bool), span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::BoolLit(*b),
                    ty: Type::Prim(PrimType::Bool),
                    span,
                })
            }
            Pattern::CharLit(c) => {
                self.unify(expected_ty, &Type::Prim(PrimType::Char), span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::CharLit(*c),
                    ty: Type::Prim(PrimType::Char),
                    span,
                })
            }
            Pattern::StrLit(s) => {
                self.unify(expected_ty, &Type::Prim(PrimType::Str), span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::StrLit(s.clone()),
                    ty: Type::Prim(PrimType::Str),
                    span,
                })
            }
            Pattern::NilLit => {
                self.unify(expected_ty, &Type::Prim(PrimType::Unit), span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::NilLit,
                    ty: Type::Prim(PrimType::Unit),
                    span,
                })
            }
            Pattern::Tuple(subpats) => {
                let elem_tys: Vec<Type> = (0..subpats.len())
                    .map(|_| self.fresh_ty(Constraint::Any))
                    .collect();
                let tup_ty = Type::Tuple(elem_tys.clone());
                self.unify(expected_ty, &tup_ty, span)?;
                let mut typed_subs = Vec::with_capacity(subpats.len());
                for (sp, ety) in subpats.iter().zip(elem_tys.iter()) {
                    typed_subs.push(self.check_pattern(sp, ety, bindings)?);
                }
                Ok(TypedPattern {
                    kind: TypedPatternKind::Tuple(typed_subs),
                    ty: tup_ty,
                    span,
                })
            }
            Pattern::Ctor { name, args } => {
                let Some((ctor_kind, scheme)) = self.ctors.get(name).cloned() else {
                    return Err(CompileError::new(
                        "type",
                        format!("unknown constructor `{name}` in pattern"),
                        span,
                    ));
                };
                let (inst_ty, type_args) = self.instantiate(&scheme);
                let Type::Func(field_tys, ret_ty) = inst_ty else {
                    unreachable!("constructor scheme must be a function");
                };
                if args.len() != field_tys.len() {
                    return Err(CompileError::new(
                        "type",
                        format!(
                            "constructor `{name}` expects {} field(s), found {}",
                            field_tys.len(),
                            args.len()
                        ),
                        span,
                    ));
                }
                self.unify(expected_ty, &ret_ty, span)?;
                let mut typed_args = Vec::with_capacity(args.len());
                for (arg_pat, fty) in args.iter().zip(field_tys.iter()) {
                    typed_args.push(self.check_pattern(arg_pat, fty, bindings)?);
                }
                let kind = match ctor_kind {
                    CtorKind::Record { record_name } => TypedPatternKind::Record {
                        record_name,
                        type_args,
                        args: typed_args,
                    },
                    CtorKind::Variant {
                        adt_name,
                        variant_idx,
                        ..
                    } => TypedPatternKind::Variant {
                        adt_name,
                        variant_idx,
                        type_args,
                        args: typed_args,
                    },
                };
                Ok(TypedPattern {
                    kind,
                    ty: *ret_ty,
                    span,
                })
            }
        }
    }

    /// Maranget-style pattern-matrix exhaustiveness check.
    /// Returns `Some(witness_vec)` if a value of `types` is not covered by `matrix`.
    pub(super) fn find_missing_pattern(
        &mut self,
        types: &[Type],
        matrix: &[Vec<TypedPattern>],
    ) -> Option<Vec<String>> {
        if matrix.is_empty() {
            return Some(vec!["_".to_string(); types.len()]);
        }
        if types.is_empty() {
            return None;
        }

        let rest_tys = &types[1..];
        // If column 0 is solely wildcards/variables, drop it without expanding
        // constructors; this guarantees termination for direct and mutually
        // recursive records and single-variant ADTs while still checking remaining columns.
        if matrix.iter().all(|row| is_wildcard_like(&row[0])) {
            let rest_matrix: Vec<Vec<TypedPattern>> =
                matrix.iter().map(|row| row[1..].to_vec()).collect();
            return self
                .find_missing_pattern(rest_tys, &rest_matrix)
                .map(|mut w| {
                    w.insert(0, "_".to_string());
                    w
                });
        }

        let ty0 = self.resolve_deep(&types[0]);

        match &ty0 {
            Type::Prim(PrimType::Unit) => {
                // Single constructor `nil` (arity 0)
                let spec: Vec<Vec<TypedPattern>> =
                    matrix.iter().map(|row| row[1..].to_vec()).collect();
                self.find_missing_pattern(rest_tys, &spec).map(|mut w| {
                    w.insert(0, "nil".to_string());
                    w
                })
            }
            Type::Prim(PrimType::Bool) => {
                let mut has_true = false;
                let mut has_false = false;
                for row in matrix {
                    match &row[0].kind {
                        TypedPatternKind::BoolLit(true) => has_true = true,
                        TypedPatternKind::BoolLit(false) => has_false = true,
                        _ => {}
                    }
                }
                if has_true && has_false {
                    for val in [true, false] {
                        let spec = specialize_bool(matrix, val);
                        if let Some(mut w) = self.find_missing_pattern(rest_tys, &spec) {
                            w.insert(0, val.to_string());
                            return Some(w);
                        }
                    }
                    None
                } else {
                    let def = default_matrix(matrix);
                    self.find_missing_pattern(rest_tys, &def).map(|mut w| {
                        let missing = if !has_true { "true" } else { "false" };
                        w.insert(0, missing.to_string());
                        w
                    })
                }
            }
            Type::Tuple(elem_tys) => {
                let arity = elem_tys.len();
                let spec = specialize_tuple(matrix, arity);
                let mut next_tys = elem_tys.clone();
                next_tys.extend_from_slice(rest_tys);
                self.find_missing_pattern(&next_tys, &spec).map(|w| {
                    let elem_w = w[..arity].join(" ");
                    let mut out = vec![format!("(tuple {elem_w})")];
                    out.extend_from_slice(&w[arity..]);
                    out
                })
            }
            Type::Named(name, type_args) if self.records.contains_key(name) => {
                let rec = self.records[name].clone();
                let mut subst = HashMap::new();
                for (&tv, arg) in rec.type_params.iter().zip(type_args.iter()) {
                    subst.insert(tv, arg.clone());
                }
                let field_tys: Vec<Type> = rec
                    .fields
                    .iter()
                    .map(|(_, fty)| subst_type(fty, &subst))
                    .collect();
                let arity = field_tys.len();
                let spec = specialize_record(matrix, arity);
                let mut next_tys = field_tys;
                next_tys.extend_from_slice(rest_tys);
                self.find_missing_pattern(&next_tys, &spec).map(|w| {
                    let witness = if arity == 0 {
                        format!("({name})")
                    } else {
                        format!("({name} {})", w[..arity].join(" "))
                    };
                    let mut out = vec![witness];
                    out.extend_from_slice(&w[arity..]);
                    out
                })
            }
            Type::Named(name, type_args) if self.adts.contains_key(name) => {
                let adt = self.adts[name].clone();
                let mut seen_variants = HashSet::new();
                for row in matrix {
                    if let TypedPatternKind::Variant { variant_idx, .. } = &row[0].kind {
                        seen_variants.insert(*variant_idx);
                    }
                }
                let mut subst = HashMap::new();
                for (&tv, arg) in adt.type_params.iter().zip(type_args.iter()) {
                    subst.insert(tv, arg.clone());
                }

                if seen_variants.len() == adt.variants.len() {
                    // All variants appear: specialize each variant individually
                    for (v_idx, v) in adt.variants.iter().enumerate() {
                        let field_tys: Vec<Type> =
                            v.fields.iter().map(|fty| subst_type(fty, &subst)).collect();
                        let arity = field_tys.len();
                        let spec = specialize_variant(matrix, v_idx, arity);
                        let mut next_tys = field_tys;
                        next_tys.extend_from_slice(rest_tys);
                        if let Some(w) = self.find_missing_pattern(&next_tys, &spec) {
                            let witness = if arity == 0 {
                                format!("({})", v.name)
                            } else {
                                format!("({} {})", v.name, w[..arity].join(" "))
                            };
                            let mut out = vec![witness];
                            out.extend_from_slice(&w[arity..]);
                            return Some(out);
                        }
                    }
                    None
                } else {
                    // Some variant does not appear in column 0: check wildcard/var rows only
                    let def = default_matrix(matrix);
                    self.find_missing_pattern(rest_tys, &def).map(|mut w| {
                        let missing = adt
                            .variants
                            .iter()
                            .enumerate()
                            .find(|(idx, _)| !seen_variants.contains(idx))
                            .map(|(_, v)| {
                                if v.fields.is_empty() {
                                    format!("({})", v.name)
                                } else {
                                    let blanks = vec!["_"; v.fields.len()].join(" ");
                                    format!("({} {blanks})", v.name)
                                }
                            })
                            .unwrap_or_else(|| "_".to_string());
                        w.insert(0, missing);
                        w
                    })
                }
            }
            _ => {
                // Infinite domain (numbers, char, func, unconstrained var): need wildcard/var
                let def = default_matrix(matrix);
                self.find_missing_pattern(rest_tys, &def).map(|mut w| {
                    w.insert(0, "_".to_string());
                    w
                })
            }
        }
    }
}

fn is_wildcard_like(pat: &TypedPattern) -> bool {
    matches!(
        pat.kind,
        TypedPatternKind::Wildcard | TypedPatternKind::Var(_)
    )
}

fn wildcard_pat() -> TypedPattern {
    TypedPattern {
        kind: TypedPatternKind::Wildcard,
        ty: Type::Prim(PrimType::Unit),
        span: Span::default(),
    }
}

fn default_matrix(matrix: &[Vec<TypedPattern>]) -> Vec<Vec<TypedPattern>> {
    matrix
        .iter()
        .filter(|row| is_wildcard_like(&row[0]))
        .map(|row| row[1..].to_vec())
        .collect()
}

fn specialize_bool(matrix: &[Vec<TypedPattern>], val: bool) -> Vec<Vec<TypedPattern>> {
    let mut out = Vec::new();
    for row in matrix {
        match &row[0].kind {
            TypedPatternKind::BoolLit(b) if *b == val => out.push(row[1..].to_vec()),
            TypedPatternKind::Wildcard | TypedPatternKind::Var(_) => out.push(row[1..].to_vec()),
            _ => {}
        }
    }
    out
}

fn specialize_tuple(matrix: &[Vec<TypedPattern>], arity: usize) -> Vec<Vec<TypedPattern>> {
    let mut out = Vec::new();
    for row in matrix {
        match &row[0].kind {
            TypedPatternKind::Tuple(sub) => {
                let mut r = sub.clone();
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            TypedPatternKind::Wildcard | TypedPatternKind::Var(_) => {
                let mut r = vec![wildcard_pat(); arity];
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            _ => {}
        }
    }
    out
}

fn specialize_record(matrix: &[Vec<TypedPattern>], arity: usize) -> Vec<Vec<TypedPattern>> {
    let mut out = Vec::new();
    for row in matrix {
        match &row[0].kind {
            TypedPatternKind::Record { args, .. } => {
                let mut r = args.clone();
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            TypedPatternKind::Wildcard | TypedPatternKind::Var(_) => {
                let mut r = vec![wildcard_pat(); arity];
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            _ => {}
        }
    }
    out
}

fn specialize_variant(
    matrix: &[Vec<TypedPattern>],
    target_idx: usize,
    arity: usize,
) -> Vec<Vec<TypedPattern>> {
    let mut out = Vec::new();
    for row in matrix {
        match &row[0].kind {
            TypedPatternKind::Variant {
                variant_idx, args, ..
            } if *variant_idx == target_idx => {
                let mut r = args.clone();
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            TypedPatternKind::Wildcard | TypedPatternKind::Var(_) => {
                let mut r = vec![wildcard_pat(); arity];
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            _ => {}
        }
    }
    out
}
