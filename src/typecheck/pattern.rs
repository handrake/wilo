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
                match classify_bool_column(has_true, has_false) {
                    BoolColDecision::SplitBoth => {
                        for val in [true, false] {
                            let spec = specialize_bool(matrix, val);
                            if let Some(mut w) = self.find_missing_pattern(rest_tys, &spec) {
                                w.insert(0, val.to_string());
                                return Some(w);
                            }
                        }
                        None
                    }
                    BoolColDecision::DefaultMissing(missing_val) => {
                        let def = default_matrix(matrix);
                        self.find_missing_pattern(rest_tys, &def).map(|mut w| {
                            w.insert(0, missing_val.to_string());
                            w
                        })
                    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoolColDecision {
    SplitBoth,
    DefaultMissing(bool),
}

/// Maranget column-0 decision for a `Bool` scrutinee column.
fn classify_bool_column(has_true: bool, has_false: bool) -> BoolColDecision {
    if has_true && has_false {
        BoolColDecision::SplitBoth
    } else {
        BoolColDecision::DefaultMissing(!has_true)
    }
}

/// Pure row-inclusion predicate shared by `specialize_bool` and Kani proofs.
fn bool_row_kept(head_lit: Option<bool>, target: bool) -> bool {
    match head_lit {
        Some(b) => b == target,
        None => true, // wildcard / var matches every bool
    }
}

/// Pure row-inclusion predicate shared by `specialize_variant` and Kani proofs.
fn variant_row_kept(head_variant: Option<usize>, target_idx: usize) -> bool {
    match head_variant {
        Some(idx) => idx == target_idx,
        None => true, // wildcard / var matches every variant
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
        let head = match &row[0].kind {
            TypedPatternKind::BoolLit(b) => Some(Some(*b)),
            TypedPatternKind::Wildcard | TypedPatternKind::Var(_) => Some(None),
            _ => None,
        };
        if let Some(head_lit) = head
            && bool_row_kept(head_lit, val)
        {
            out.push(row[1..].to_vec());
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
            } if variant_row_kept(Some(*variant_idx), target_idx) => {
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

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    const MAX_ROWS: usize = 4;

    /// Stack-allocated `Bool` pattern cell (`None` = wildcard/var, `Some(b)` = literal).
    type BoolCell = Option<bool>;

    fn any_bool_cell() -> BoolCell {
        match kani::any::<u8>() {
            0 => None,
            1 => Some(false),
            2 => Some(true),
            _ => {
                kani::assume(false);
                unreachable!()
            }
        }
    }

    fn bool_cell_matches(cell: BoolCell, v: bool) -> bool {
        match cell {
            None => true,
            Some(b) => b == v,
        }
    }

    /// 1-column Bool exhaustiveness mirroring `find_missing_pattern` using `classify_bool_column`.
    fn missing_bool_1col(rows: &[BoolCell; MAX_ROWS], n_rows: usize) -> Option<bool> {
        if n_rows == 0 {
            return Some(false);
        }
        let mut all_wild = true;
        let mut has_true = false;
        let mut has_false = false;
        let mut i = 0;
        while i < n_rows {
            match rows[i] {
                None => {}
                Some(true) => {
                    all_wild = false;
                    has_true = true;
                }
                Some(false) => {
                    all_wild = false;
                    has_false = true;
                }
            }
            i += 1;
        }
        if all_wild {
            return None;
        }
        match classify_bool_column(has_true, has_false) {
            BoolColDecision::SplitBoth => None,
            BoolColDecision::DefaultMissing(missing_val) => {
                // Default matrix has a row iff some row has a wildcard in column 0.
                let mut has_wild = false;
                let mut j = 0;
                while j < n_rows {
                    if rows[j].is_none() {
                        has_wild = true;
                    }
                    j += 1;
                }
                if has_wild { None } else { Some(missing_val) }
            }
        }
    }

    /// 2-column `Bool x Bool` exhaustiveness mirroring `find_missing_pattern`.
    fn missing_bool_2col(rows: &[[BoolCell; 2]; MAX_ROWS], n_rows: usize) -> Option<(bool, bool)> {
        if n_rows == 0 {
            return Some((false, false));
        }
        let mut all_wild = true;
        let mut has_true = false;
        let mut has_false = false;
        let mut i = 0;
        while i < n_rows {
            match rows[i][0] {
                None => {}
                Some(true) => {
                    all_wild = false;
                    has_true = true;
                }
                Some(false) => {
                    all_wild = false;
                    has_false = true;
                }
            }
            i += 1;
        }
        if all_wild {
            let mut col1 = [None; MAX_ROWS];
            let mut j = 0;
            while j < n_rows {
                col1[j] = rows[j][1];
                j += 1;
            }
            return missing_bool_1col(&col1, n_rows).map(|b1| (false, b1));
        }

        match classify_bool_column(has_true, has_false) {
            BoolColDecision::SplitBoth => {
                for val in [true, false] {
                    let mut spec = [None; MAX_ROWS];
                    let mut spec_len = 0;
                    let mut j = 0;
                    while j < n_rows {
                        if bool_row_kept(rows[j][0], val) {
                            spec[spec_len] = rows[j][1];
                            spec_len += 1;
                        }
                        j += 1;
                    }
                    if let Some(b1) = missing_bool_1col(&spec, spec_len) {
                        return Some((val, b1));
                    }
                }
                None
            }
            BoolColDecision::DefaultMissing(missing_val) => {
                let mut def = [None; MAX_ROWS];
                let mut def_len = 0;
                let mut j = 0;
                while j < n_rows {
                    if rows[j][0].is_none() {
                        def[def_len] = rows[j][1];
                        def_len += 1;
                    }
                    j += 1;
                }
                missing_bool_1col(&def, def_len).map(|b1| (missing_val, b1))
            }
        }
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn verify_specialize_bool_arity_and_soundness() {
        let n_rows: usize = kani::any();
        kani::assume(n_rows <= MAX_ROWS);

        let mut rows = [[None; 2]; MAX_ROWS];
        let mut i = 0;
        while i < n_rows {
            rows[i] = [any_bool_cell(), any_bool_cell()];
            i += 1;
        }

        let v0: bool = kani::any();
        let v1: bool = kani::any();

        // Specialize column 0 on v0.
        let mut spec = [None; MAX_ROWS];
        let mut spec_len = 0;
        let mut r = 0;
        while r < n_rows {
            if bool_row_kept(rows[r][0], v0) {
                spec[spec_len] = rows[r][1];
                spec_len += 1;
            }
            r += 1;
        }
        assert!(spec_len <= n_rows);

        // Soundness: (v0, v1) matches original matrix iff v1 matches specialized matrix.
        let mut orig_matched = false;
        let mut j = 0;
        while j < n_rows {
            if bool_cell_matches(rows[j][0], v0) && bool_cell_matches(rows[j][1], v1) {
                orig_matched = true;
            }
            j += 1;
        }
        let mut spec_matched = false;
        let mut k = 0;
        while k < spec_len {
            if bool_cell_matches(spec[k], v1) {
                spec_matched = true;
            }
            k += 1;
        }
        assert_eq!(orig_matched, spec_matched);
        kani::cover!(orig_matched, "row matched after bool specialization");
        kani::cover!(!orig_matched, "no row matched after bool specialization");
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn verify_specialize_tuple_arity() {
        // 2-tuple pattern in column 0 (`None` = wildcard, `Some([p0, p1])` = tuple pattern)
        // plus 1 trailing bool column.
        let n_rows: usize = kani::any();
        kani::assume(n_rows <= 3);

        let mut rows: [(Option<[BoolCell; 2]>, BoolCell); 3] = [(None, None); 3];
        let mut i = 0;
        while i < n_rows {
            let col0 = if kani::any::<bool>() {
                None
            } else {
                Some([any_bool_cell(), any_bool_cell()])
            };
            rows[i] = (col0, any_bool_cell());
            i += 1;
        }

        let t0: bool = kani::any();
        let t1: bool = kani::any();
        let tail: bool = kani::any();

        // Specialize 2-tuple column: every output row has width (cols - 1) + arity = 3.
        let mut spec: [[BoolCell; 3]; 3] = [[None; 3]; 3];
        let mut r = 0;
        while r < n_rows {
            let (head, rest) = rows[r];
            let expanded = match head {
                Some([p0, p1]) => [p0, p1, rest],
                None => [None, None, rest],
            };
            spec[r] = expanded;
            r += 1;
        }

        // Exact matching equivalence between tuple pattern and expanded 3-column matrix.
        let mut orig_matched = false;
        let mut spec_matched = false;
        let mut j = 0;
        while j < n_rows {
            let (head, rest) = rows[j];
            let head_ok = match head {
                None => true,
                Some([p0, p1]) => bool_cell_matches(p0, t0) && bool_cell_matches(p1, t1),
            };
            if head_ok && bool_cell_matches(rest, tail) {
                orig_matched = true;
            }
            if bool_cell_matches(spec[j][0], t0)
                && bool_cell_matches(spec[j][1], t1)
                && bool_cell_matches(spec[j][2], tail)
            {
                spec_matched = true;
            }
            j += 1;
        }
        assert_eq!(orig_matched, spec_matched);
        kani::cover!(orig_matched, "tuple pattern matched");
        kani::cover!(!orig_matched, "tuple pattern did not match");
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn verify_specialize_variant_soundness() {
        // 2-variant ADT: Variant 0 (arity 0, e.g. None) and Variant 1 (arity 1 Bool, e.g. Some(bool)).
        // Row head: None = wildcard, Some((0, None)) = V0, Some((1, payload)) = V1(payload).
        let n_rows: usize = kani::any();
        kani::assume(n_rows <= MAX_ROWS);

        let mut rows: [(Option<(usize, BoolCell)>, BoolCell); MAX_ROWS] = [(None, None); MAX_ROWS];
        let mut i = 0;
        while i < n_rows {
            let head = match kani::any::<u8>() {
                0 => None,
                1 => Some((0usize, None)),
                2 => Some((1usize, any_bool_cell())),
                _ => {
                    kani::assume(false);
                    unreachable!()
                }
            };
            rows[i] = (head, any_bool_cell());
            i += 1;
        }

        // Concrete scrutinee: variant 1 with bool payload `pv` and trailing bool `tail`.
        let target_idx: usize = if kani::any::<bool>() { 0 } else { 1 };
        let pv: bool = kani::any();
        let tail: bool = kani::any();

        // Specialize on `target_idx`.
        let mut spec: [[BoolCell; 2]; MAX_ROWS] = [[None; 2]; MAX_ROWS];
        let mut spec_len = 0;
        let mut r = 0;
        while r < n_rows {
            let (head, rest) = rows[r];
            let head_variant = head.map(|(idx, _)| idx);
            if variant_row_kept(head_variant, target_idx) {
                let payload = match head {
                    Some((_, p)) => p,
                    None => None, // wildcard expands to wildcard payload
                };
                spec[spec_len] = [payload, rest];
                spec_len += 1;
            }
            r += 1;
        }

        let mut orig_matched = false;
        let mut j = 0;
        while j < n_rows {
            let (head, rest) = rows[j];
            let head_ok = match head {
                None => true,
                Some((0, _)) => target_idx == 0,
                Some((1, p)) => target_idx == 1 && bool_cell_matches(p, pv),
                _ => false,
            };
            if head_ok && bool_cell_matches(rest, tail) {
                orig_matched = true;
            }
            j += 1;
        }

        let mut spec_matched = false;
        let mut k = 0;
        while k < spec_len {
            let payload_ok = if target_idx == 0 {
                true
            } else {
                bool_cell_matches(spec[k][0], pv)
            };
            if payload_ok && bool_cell_matches(spec[k][1], tail) {
                spec_matched = true;
            }
            k += 1;
        }

        assert_eq!(orig_matched, spec_matched);
        kani::cover!(target_idx == 0 && orig_matched, "arity-0 variant matched");
        kani::cover!(target_idx == 1 && orig_matched, "arity-1 variant matched");
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn verify_bool_matrix_witness_soundness() {
        let n_rows: usize = kani::any();
        kani::assume(n_rows <= MAX_ROWS);

        let mut rows = [[None; 2]; MAX_ROWS];
        let mut i = 0;
        while i < n_rows {
            rows[i] = [any_bool_cell(), any_bool_cell()];
            i += 1;
        }

        let matches_any = |b0: bool, b1: bool| -> bool {
            let mut j = 0;
            while j < n_rows {
                if bool_cell_matches(rows[j][0], b0) && bool_cell_matches(rows[j][1], b1) {
                    return true;
                }
                j += 1;
            }
            false
        };

        match missing_bool_2col(&rows, n_rows) {
            Some((w0, w1)) => {
                kani::cover!(
                    true,
                    "non-exhaustive matrix produces counterexample witness"
                );
                // Witness soundness: counterexample is genuinely uncovered.
                assert!(!matches_any(w0, w1));
            }
            None => {
                kani::cover!(true, "exhaustive matrix returns None");
                // Completeness: every (b0, b1) in {false, true}^2 is covered.
                assert!(matches_any(false, false));
                assert!(matches_any(false, true));
                assert!(matches_any(true, false));
                assert!(matches_any(true, true));
            }
        }
    }
}
