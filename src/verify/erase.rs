use std::collections::HashMap;

use crate::ast::PrimType;
use crate::typecheck::{TypedExpr, TypedExprKind, TypedPattern, TypedPatternKind, TypedProgram};
use crate::types::Type;

struct EraseMaps {
    /// For each `defn`: mask of ghost parameters (`true` = erased).
    defn_ghost_params: HashMap<String, Vec<bool>>,
    /// For each `defrecord`: mask of ghost fields (`true` = erased) and old->new index map.
    record_ghost_fields: HashMap<String, Vec<bool>>,
    record_field_remap: HashMap<String, Vec<Option<usize>>>,
    /// For each `(adt_name, variant_idx)`: mask of ghost fields (`true` = erased).
    variant_ghost_fields: HashMap<(String, usize), Vec<bool>>,
}

/// Erases all specification-only and ghost constructs from `TypedProgram` prior to lowering
/// (RFC-12 Section 3.3, RFC-14, RFC-15, RFC-16 Section 5).
pub fn erase_program(program: &mut TypedProgram) {
    let mut maps = EraseMaps {
        defn_ghost_params: HashMap::new(),
        record_ghost_fields: HashMap::new(),
        record_field_remap: HashMap::new(),
        variant_ghost_fields: HashMap::new(),
    };

    // 1. Snapshot ghost masks and strip ghost fields from records & ADTs.
    for (rname, rec) in &mut program.records {
        let mask = rec.ghost_fields.clone();
        let mut remap = Vec::with_capacity(mask.len());
        let mut new_fields = Vec::new();
        for (field, &is_ghost) in rec.fields.drain(..).zip(mask.iter()) {
            if is_ghost {
                remap.push(None);
            } else {
                let new_idx = new_fields.len();
                new_fields.push(field);
                remap.push(Some(new_idx));
            }
        }
        rec.fields = new_fields;
        rec.ghost_fields = vec![false; rec.fields.len()];
        rec.invariants.clear();
        maps.record_ghost_fields.insert(rname.clone(), mask);
        maps.record_field_remap.insert(rname.clone(), remap);
    }

    for (aname, adt) in &mut program.adts {
        adt.invariants.clear();
        for (v_idx, v) in adt.variants.iter_mut().enumerate() {
            v.invariant = None;
            let mask = v.ghost_fields.clone();
            let mut new_fields = Vec::new();
            for (fty, &is_ghost) in v.fields.drain(..).zip(mask.iter()) {
                if !is_ghost {
                    new_fields.push(fty);
                }
            }
            v.fields = new_fields;
            v.ghost_fields = vec![false; v.fields.len()];
            maps.variant_ghost_fields
                .insert((aname.clone(), v_idx), mask);
        }
    }

    // 2. Snapshot ghost param masks and strip ghost params + contracts from defns.
    for (name, defn) in &mut program.defns {
        let mask = defn.ghost_params.clone();
        if mask.iter().any(|&g| g) {
            let mut new_params = Vec::new();
            for (p, &is_ghost) in defn.params.drain(..).zip(mask.iter()) {
                if !is_ghost {
                    new_params.push(p);
                }
            }
            defn.params = new_params;
            defn.ghost_params = vec![false; defn.params.len()];
            if let Type::Func(param_tys, ret_ty) = &defn.scheme.ty {
                let kept_tys = param_tys
                    .iter()
                    .zip(mask.iter())
                    .filter(|(_, is_g)| !**is_g)
                    .map(|(t, _)| t.clone())
                    .collect();
                defn.scheme.ty = Type::Func(kept_tys, ret_ty.clone());
            }
        }
        defn.contract.requires.clear();
        defn.contract.ensures.clear();
        maps.defn_ghost_params.insert(name.clone(), mask);
    }

    // 3. Remove all `defspec` definitions completely.
    program.specs.clear();
    program.spec_order.clear();

    // 4. Rewrite all `defn` bodies (dropping ghost args, unwrapping `let-ghost`, eliding `ghost`).
    for defn in program.defns.values_mut() {
        erase_body(&mut defn.body, &maps);
    }
}

fn erase_body(exprs: &mut Vec<TypedExpr>, maps: &EraseMaps) {
    let last_idx = exprs.len().saturating_sub(1);
    let mut out = Vec::with_capacity(exprs.len());
    for (idx, mut e) in exprs.drain(..).enumerate() {
        let is_last = idx == last_idx;
        if !is_last && matches!(e.kind, TypedExprKind::Ghost(_)) {
            // Pure ghost statement: drop completely (zero Wasm instructions).
            continue;
        }
        erase_expr(&mut e, maps);
        out.push(e);
    }
    if out.is_empty() {
        out.push(TypedExpr {
            kind: TypedExprKind::NilLit,
            ty: Type::Prim(PrimType::Unit),
            span: crate::span::Span::default(),
        });
    }
    *exprs = out;
}

fn erase_expr(expr: &mut TypedExpr, maps: &EraseMaps) {
    match &mut expr.kind {
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::StrLit(_)
        | TypedExprKind::NilLit
        | TypedExprKind::LocalVar(_)
        | TypedExprKind::DefnRef { .. }
        | TypedExprKind::BuiltinRef { .. }
        | TypedExprKind::RecordCtorRef { .. }
        | TypedExprKind::VariantCtorRef { .. } => {}

        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) => {
            for e in elems {
                erase_expr(e, maps);
            }
        }
        TypedExprKind::Do(elems) => {
            erase_body(elems, maps);
            if elems.len() == 1 {
                *expr = elems.pop().unwrap();
            }
        }
        TypedExprKind::TupleGet { target, .. } => erase_expr(target, maps),
        TypedExprKind::RecordGet {
            target,
            record_name,
            field_index,
            ..
        } => {
            erase_expr(target, maps);
            if let Some(remap) = maps.record_field_remap.get(record_name) {
                if let Some(Some(new_idx)) = remap.get(*field_index) {
                    *field_index = *new_idx;
                }
            }
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            erase_expr(cond, maps);
            erase_expr(then_br, maps);
            erase_expr(else_br, maps);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            erase_expr(scrutinee, maps);
            for arm in arms {
                erase_pattern(&mut arm.pattern, maps);
                erase_body(&mut arm.body, maps);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for (_, _, val) in bindings {
                erase_expr(val, maps);
            }
            erase_body(body, maps);
        }
        TypedExprKind::LetGhost { body, .. } => {
            let mut body_exprs = std::mem::take(body);
            erase_body(&mut body_exprs, maps);
            if body_exprs.len() == 1 {
                *expr = body_exprs.pop().unwrap();
            } else {
                expr.kind = TypedExprKind::Do(body_exprs);
            }
        }
        TypedExprKind::Ghost(_) => {
            expr.kind = TypedExprKind::NilLit;
            expr.ty = Type::Prim(PrimType::Unit);
        }
        TypedExprKind::LetRec { bindings, body } => {
            for b in bindings {
                b.contract.requires.clear();
                b.contract.ensures.clear();
                erase_body(&mut b.body, maps);
            }
            erase_body(body, maps);
        }
        TypedExprKind::Fn { body, .. } => {
            erase_body(body, maps);
        }
        TypedExprKind::Call { callee, args } => {
            let ghost_mask: Option<&[bool]> = match &callee.kind {
                TypedExprKind::DefnRef { name, .. } => {
                    maps.defn_ghost_params.get(name).map(Vec::as_slice)
                }
                TypedExprKind::RecordCtorRef { record_name, .. } => {
                    maps.record_ghost_fields.get(record_name).map(Vec::as_slice)
                }
                TypedExprKind::VariantCtorRef {
                    adt_name,
                    variant_idx,
                    ..
                } => maps
                    .variant_ghost_fields
                    .get(&(adt_name.clone(), *variant_idx))
                    .map(Vec::as_slice),
                _ => None,
            };

            if let Some(mask) = ghost_mask {
                if mask.iter().any(|&g| g) {
                    let mut kept_args = Vec::new();
                    for (arg, &is_ghost) in args.drain(..).zip(mask.iter()) {
                        if !is_ghost {
                            kept_args.push(arg);
                        }
                    }
                    *args = kept_args;
                    if let Type::Func(param_tys, ret_ty) = &callee.ty {
                        let kept_tys = param_tys
                            .iter()
                            .zip(mask.iter())
                            .filter(|(_, is_g)| !**is_g)
                            .map(|(t, _)| t.clone())
                            .collect();
                        callee.ty = Type::Func(kept_tys, ret_ty.clone());
                    }
                }
            }

            erase_expr(callee, maps);
            for a in args {
                erase_expr(a, maps);
            }
        }
        TypedExprKind::SpecRef { .. }
        | TypedExprKind::Implies { .. }
        | TypedExprKind::Iff { .. }
        | TypedExprKind::Forall { .. }
        | TypedExprKind::Exists { .. } => {}
    }
}

fn erase_pattern(pat: &mut TypedPattern, maps: &EraseMaps) {
    match &mut pat.kind {
        TypedPatternKind::Tuple(subs) => {
            for p in subs {
                erase_pattern(p, maps);
            }
        }
        TypedPatternKind::Record {
            record_name, args, ..
        } => {
            if let Some(mask) = maps.record_ghost_fields.get(record_name) {
                if mask.iter().any(|&g| g) {
                    let kept: Vec<TypedPattern> = args
                        .drain(..)
                        .zip(mask.iter())
                        .filter(|(_, is_g)| !**is_g)
                        .map(|(p, _)| p)
                        .collect();
                    *args = kept;
                }
            }
            for p in args {
                erase_pattern(p, maps);
            }
        }
        TypedPatternKind::Variant {
            adt_name,
            variant_idx,
            args,
            ..
        } => {
            if let Some(mask) = maps
                .variant_ghost_fields
                .get(&(adt_name.clone(), *variant_idx))
            {
                if mask.iter().any(|&g| g) {
                    let kept: Vec<TypedPattern> = args
                        .drain(..)
                        .zip(mask.iter())
                        .filter(|(_, is_g)| !**is_g)
                        .map(|(p, _)| p)
                        .collect();
                    *args = kept;
                }
            }
            for p in args {
                erase_pattern(p, maps);
            }
        }
        TypedPatternKind::Wildcard
        | TypedPatternKind::Var(_)
        | TypedPatternKind::IntLit(_)
        | TypedPatternKind::FloatLit(_)
        | TypedPatternKind::BoolLit(_)
        | TypedPatternKind::CharLit(_)
        | TypedPatternKind::StrLit(_)
        | TypedPatternKind::NilLit => {}
    }
}
