use std::collections::{HashMap, HashSet};

use crate::ast::PrimType;
use crate::span::{CompileError, Span};
use crate::typecheck::{
    Builtin, TypedAdtDef, TypedContract, TypedExpr, TypedExprKind, TypedPattern, TypedPatternKind,
    TypedProgram, TypedRecordDef,
};
use crate::types::{Type, TypeVarId};

use super::spec_check::{is_spec_only_builtin, type_contains_spec_int};

const CONTRACT_RET_VAR: &str = "__wilo_contract_ret";

struct InstrumentCtx {
    records: HashMap<String, TypedRecordDef>,
    adts: HashMap<String, TypedAdtDef>,
    record_ghosts: HashMap<String, Vec<bool>>,
    strict: bool,
    next_id: usize,
}

impl InstrumentCtx {
    fn fresh_name(&mut self, prefix: &str) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("__wilo_{prefix}_{id}")
    }
}

/// Instruments executable `requires`, `ensures`, and `defrecord`/`deftype` constructor
/// `invariant` clauses into runtime assertions when `VerifyMode::CheckContracts` is active
/// (RFC-14 Section 4.1, RFC-15 Section 4.1, RFC-17 Section 4).
pub fn instrument_contracts(program: &mut TypedProgram, strict: bool) -> Result<(), CompileError> {
    let record_ghosts: HashMap<String, Vec<bool>> = program
        .records
        .iter()
        .map(|(k, r)| (k.clone(), r.ghost_fields.clone()))
        .collect();
    let mut ctx = InstrumentCtx {
        records: program.records.clone(),
        adts: program.adts.clone(),
        record_ghosts,
        strict,
        next_id: 0,
    };

    for name in &program.defn_order {
        let defn = program.defns.get_mut(name).unwrap();
        let ghost_params: HashSet<String> = defn
            .params
            .iter()
            .zip(defn.ghost_params.iter())
            .filter(|(_, is_g)| **is_g)
            .map(|((p, _), _)| p.clone())
            .collect();
        for expr in &mut defn.body {
            instrument_expr(expr, &ghost_params, &mut ctx)?;
        }
        let contract = std::mem::take(&mut defn.contract);
        let ret_ty = defn.ret_ty.clone();
        let body = std::mem::take(&mut defn.body);
        defn.body = wrap_with_contract(
            contract,
            body,
            &ret_ty,
            defn.span,
            name,
            &ghost_params,
            &ctx,
        )?;
    }
    Ok(())
}

fn instrument_expr(
    expr: &mut TypedExpr,
    ghost_vars: &HashSet<String>,
    ctx: &mut InstrumentCtx,
) -> Result<(), CompileError> {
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
        | TypedExprKind::VariantCtorRef { .. } => Ok(()),
        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) | TypedExprKind::Do(elems) => {
            for e in elems {
                instrument_expr(e, ghost_vars, ctx)?;
            }
            Ok(())
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            instrument_expr(target, ghost_vars, ctx)
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            instrument_expr(cond, ghost_vars, ctx)?;
            instrument_expr(then_br, ghost_vars, ctx)?;
            instrument_expr(else_br, ghost_vars, ctx)
        }
        TypedExprKind::Match { scrutinee, arms } => {
            instrument_expr(scrutinee, ghost_vars, ctx)?;
            for arm in arms {
                for e in &mut arm.body {
                    instrument_expr(e, ghost_vars, ctx)?;
                }
            }
            Ok(())
        }
        TypedExprKind::Let { bindings, body } => {
            for (_, _, val) in bindings {
                instrument_expr(val, ghost_vars, ctx)?;
            }
            for e in body {
                instrument_expr(e, ghost_vars, ctx)?;
            }
            Ok(())
        }
        TypedExprKind::LetRec { bindings, body } => {
            for b in bindings {
                for e in &mut b.body {
                    instrument_expr(e, ghost_vars, ctx)?;
                }
                let contract = std::mem::take(&mut b.contract);
                let ret_ty = b.ret_ty.clone();
                let b_body = std::mem::take(&mut b.body);
                let b_name = b.name.clone();
                b.body = wrap_with_contract(
                    contract, b_body, &ret_ty, b.span, &b_name, ghost_vars, ctx,
                )?;
            }
            for e in body {
                instrument_expr(e, ghost_vars, ctx)?;
            }
            Ok(())
        }
        TypedExprKind::Fn { body, .. } => {
            for e in body {
                instrument_expr(e, ghost_vars, ctx)?;
            }
            Ok(())
        }
        TypedExprKind::Call { callee, args } => {
            instrument_expr(callee, ghost_vars, ctx)?;
            for a in args.iter_mut() {
                instrument_expr(a, ghost_vars, ctx)?;
            }

            // RFC-17 §4: wrap record/variant constructor calls with executable invariant checks.
            match &callee.kind {
                TypedExprKind::RecordCtorRef {
                    record_name,
                    type_args,
                } => {
                    if let Some(rec) = ctx.records.get(record_name).cloned() {
                        if !rec.invariants.is_empty() {
                            let subst = build_type_subst(&rec.type_params, type_args);
                            let wrapped = instrument_record_ctor(expr.clone(), &rec, &subst, ctx)?;
                            *expr = wrapped;
                        }
                    }
                }
                TypedExprKind::VariantCtorRef {
                    adt_name,
                    variant_idx,
                    type_args,
                    ..
                } => {
                    if let Some(adt) = ctx.adts.get(adt_name).cloned() {
                        let v_idx = *variant_idx;
                        let v = &adt.variants[v_idx];
                        if v.invariant.is_some() || !adt.invariants.is_empty() {
                            let subst = build_type_subst(&adt.type_params, type_args);
                            let wrapped =
                                instrument_variant_ctor(expr.clone(), &adt, v_idx, &subst, ctx)?;
                            *expr = wrapped;
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        }
        TypedExprKind::Implies { .. }
        | TypedExprKind::Iff { .. }
        | TypedExprKind::Forall { .. }
        | TypedExprKind::Exists { .. }
        | TypedExprKind::SpecRef { .. }
        | TypedExprKind::Ghost(_) => Ok(()),
        TypedExprKind::LetGhost { bindings, body } => {
            let mut inner_ghosts = ghost_vars.clone();
            for (n, _, _) in bindings {
                inner_ghosts.insert(n.clone());
            }
            for e in body {
                instrument_expr(e, &inner_ghosts, ctx)?;
            }
            Ok(())
        }
    }
}

fn instrument_record_ctor(
    ctor_call: TypedExpr,
    rec: &TypedRecordDef,
    subst: &HashMap<TypeVarId, Type>,
    ctx: &mut InstrumentCtx,
) -> Result<TypedExpr, CompileError> {
    let ghost_field_names: HashSet<String> = rec
        .fields
        .iter()
        .zip(rec.ghost_fields.iter())
        .filter(|(_, is_g)| **is_g)
        .map(|((fname, _), _)| fname.clone())
        .collect();

    let mut exec_invs = Vec::new();
    for inv in &rec.invariants {
        for e in &inv.exprs {
            let inst_e = subst_expr_types(e, subst);
            if let Some(reason) =
                non_executable_reason(&inst_e, &ghost_field_names, &ctx.record_ghosts)
            {
                if ctx.strict {
                    return Err(CompileError::new(
                        "contracts",
                        format!(
                            "non-executable `invariant` on `defrecord {}` cannot be checked under `--check-contracts=strict` ({reason})",
                            rec.name
                        ),
                        e.span,
                    ));
                }
                eprintln!(
                    "warning: skipping non-executable `invariant` on `defrecord {}` ({reason})",
                    rec.name
                );
                continue;
            }
            exec_invs.push(lower_executable_spec_expr(inst_e));
        }
    }
    if exec_invs.is_empty() {
        return Ok(ctor_call);
    }

    let call_span = ctor_call.span;
    let call_ty = ctor_call.ty.clone();
    let TypedExprKind::Call { callee, args } = ctor_call.kind else {
        unreachable!();
    };

    // Evaluate non-ghost arguments once into fresh temp locals; keep ghost args untouched for erasure.
    let mut temp_bindings = Vec::new();
    let mut new_args = Vec::with_capacity(args.len());
    let mut field_bindings = Vec::new();
    for ((arg, (fname, _)), &is_ghost) in args
        .into_iter()
        .zip(rec.fields.iter())
        .zip(rec.ghost_fields.iter())
    {
        if is_ghost {
            new_args.push(arg);
        } else {
            let tmp = ctx.fresh_name("inv_arg");
            let arg_ty = arg.ty.clone();
            let arg_span = arg.span;
            temp_bindings.push((tmp.clone(), arg_ty.clone(), arg));
            field_bindings.push((
                fname.clone(),
                arg_ty.clone(),
                TypedExpr {
                    kind: TypedExprKind::LocalVar(tmp.clone()),
                    ty: arg_ty.clone(),
                    span: arg_span,
                },
            ));
            new_args.push(TypedExpr {
                kind: TypedExprKind::LocalVar(tmp),
                ty: arg_ty,
                span: arg_span,
            });
        }
    }

    let check_block = TypedExpr {
        kind: TypedExprKind::Let {
            bindings: field_bindings,
            body: exec_invs.into_iter().map(make_assert).collect(),
        },
        ty: Type::Prim(PrimType::Unit),
        span: call_span,
    };

    let rebuilt_ctor = TypedExpr {
        kind: TypedExprKind::Call {
            callee,
            args: new_args,
        },
        ty: call_ty.clone(),
        span: call_span,
    };

    Ok(TypedExpr {
        kind: TypedExprKind::Let {
            bindings: temp_bindings,
            body: vec![check_block, rebuilt_ctor],
        },
        ty: call_ty,
        span: call_span,
    })
}

fn instrument_variant_ctor(
    ctor_call: TypedExpr,
    adt: &TypedAdtDef,
    variant_idx: usize,
    subst: &HashMap<TypeVarId, Type>,
    ctx: &mut InstrumentCtx,
) -> Result<TypedExpr, CompileError> {
    let variant = &adt.variants[variant_idx];

    // 1. Collect executable per-variant invariants
    let mut variant_exec_invs = Vec::new();
    let mut variant_binders: Vec<String> = Vec::new();
    if let Some(inv) = &variant.invariant {
        variant_binders = inv.binders.clone();
        let ghost_binders: HashSet<String> = inv
            .binders
            .iter()
            .zip(variant.ghost_fields.iter())
            .filter(|(_, is_g)| **is_g)
            .map(|(b, _)| b.clone())
            .collect();
        for e in &inv.exprs {
            let inst_e = subst_expr_types(e, subst);
            if let Some(reason) = non_executable_reason(&inst_e, &ghost_binders, &ctx.record_ghosts)
            {
                if ctx.strict {
                    return Err(CompileError::new(
                        "contracts",
                        format!(
                            "non-executable `invariant` on variant `{}.{}` cannot be checked under `--check-contracts=strict` ({reason})",
                            adt.name, variant.name
                        ),
                        e.span,
                    ));
                }
                eprintln!(
                    "warning: skipping non-executable `invariant` on variant `{}.{}` ({reason})",
                    adt.name, variant.name
                );
                continue;
            }
            variant_exec_invs.push(lower_executable_spec_expr(inst_e));
        }
    }

    // 2. Collect executable whole-type invariants
    let empty_ghosts = HashSet::new();
    let mut whole_exec_invs: Vec<(String, Vec<TypedExpr>, Span)> = Vec::new();
    for inv in &adt.invariants {
        let mut exprs = Vec::new();
        for e in &inv.exprs {
            let inst_e = subst_expr_types(e, subst);
            if let Some(reason) = non_executable_reason(&inst_e, &empty_ghosts, &ctx.record_ghosts)
            {
                if ctx.strict {
                    return Err(CompileError::new(
                        "contracts",
                        format!(
                            "non-executable `invariant` on `deftype {}` cannot be checked under `--check-contracts=strict` ({reason})",
                            adt.name
                        ),
                        e.span,
                    ));
                }
                eprintln!(
                    "warning: skipping non-executable `invariant` on `deftype {}` ({reason})",
                    adt.name
                );
                continue;
            }
            exprs.push(lower_executable_spec_expr(inst_e));
        }
        if !exprs.is_empty() {
            let self_name = inv
                .binders
                .first()
                .cloned()
                .unwrap_or_else(|| "_".to_string());
            whole_exec_invs.push((self_name, exprs, inv.span));
        }
    }

    if variant_exec_invs.is_empty() && whole_exec_invs.is_empty() {
        return Ok(ctor_call);
    }

    let call_span = ctor_call.span;
    let call_ty = ctor_call.ty.clone();
    let mut built_expr = ctor_call;

    // Wrap per-variant checks around the constructor call (evaluating args once)
    if !variant_exec_invs.is_empty() {
        let TypedExprKind::Call { callee, args } = built_expr.kind else {
            unreachable!();
        };
        let mut temp_bindings = Vec::new();
        let mut new_args = Vec::with_capacity(args.len());
        let mut inv_bindings = Vec::new();
        for ((arg, bname), &is_ghost) in args
            .into_iter()
            .zip(variant_binders.iter())
            .zip(variant.ghost_fields.iter())
        {
            if is_ghost {
                new_args.push(arg);
            } else {
                let tmp = ctx.fresh_name("inv_arg");
                let arg_ty = arg.ty.clone();
                let arg_span = arg.span;
                temp_bindings.push((tmp.clone(), arg_ty.clone(), arg));
                if bname != "_" {
                    inv_bindings.push((
                        bname.clone(),
                        arg_ty.clone(),
                        TypedExpr {
                            kind: TypedExprKind::LocalVar(tmp.clone()),
                            ty: arg_ty.clone(),
                            span: arg_span,
                        },
                    ));
                }
                new_args.push(TypedExpr {
                    kind: TypedExprKind::LocalVar(tmp),
                    ty: arg_ty,
                    span: arg_span,
                });
            }
        }
        let check_block = TypedExpr {
            kind: TypedExprKind::Let {
                bindings: inv_bindings,
                body: variant_exec_invs.into_iter().map(make_assert).collect(),
            },
            ty: Type::Prim(PrimType::Unit),
            span: call_span,
        };
        let rebuilt = TypedExpr {
            kind: TypedExprKind::Call {
                callee,
                args: new_args,
            },
            ty: call_ty.clone(),
            span: call_span,
        };
        built_expr = TypedExpr {
            kind: TypedExprKind::Let {
                bindings: temp_bindings,
                body: vec![check_block, rebuilt],
            },
            ty: call_ty.clone(),
            span: call_span,
        };
    }

    // Wrap whole-type `[self]` invariant checks around the constructed ADT value
    if !whole_exec_invs.is_empty() {
        let self_tmp = ctx.fresh_name("inv_self");
        let mut body_exprs = Vec::new();
        for (self_name, exprs, inv_span) in whole_exec_invs {
            let asserts: Vec<TypedExpr> = exprs.into_iter().map(make_assert).collect();
            if self_name != "_" {
                body_exprs.push(TypedExpr {
                    kind: TypedExprKind::Let {
                        bindings: vec![(
                            self_name,
                            call_ty.clone(),
                            TypedExpr {
                                kind: TypedExprKind::LocalVar(self_tmp.clone()),
                                ty: call_ty.clone(),
                                span: inv_span,
                            },
                        )],
                        body: asserts,
                    },
                    ty: Type::Prim(PrimType::Unit),
                    span: inv_span,
                });
            } else {
                body_exprs.extend(asserts);
            }
        }
        body_exprs.push(TypedExpr {
            kind: TypedExprKind::LocalVar(self_tmp.clone()),
            ty: call_ty.clone(),
            span: call_span,
        });
        built_expr = TypedExpr {
            kind: TypedExprKind::Let {
                bindings: vec![(self_tmp, call_ty.clone(), built_expr)],
                body: body_exprs,
            },
            ty: call_ty,
            span: call_span,
        };
    }

    Ok(built_expr)
}

fn build_type_subst(params: &[TypeVarId], args: &[Type]) -> HashMap<TypeVarId, Type> {
    params.iter().copied().zip(args.iter().cloned()).collect()
}

fn subst_ty(ty: &Type, subst: &HashMap<TypeVarId, Type>) -> Type {
    match ty {
        Type::Prim(p) => Type::Prim(*p),
        Type::Var(id) => subst.get(id).cloned().unwrap_or(Type::Var(*id)),
        Type::Func(ps, r) => Type::Func(
            ps.iter().map(|p| subst_ty(p, subst)).collect(),
            Box::new(subst_ty(r, subst)),
        ),
        Type::Tuple(es) => Type::Tuple(es.iter().map(|e| subst_ty(e, subst)).collect()),
        Type::Array(e) => Type::Array(Box::new(subst_ty(e, subst))),
        Type::Named(n, args) => {
            Type::Named(n.clone(), args.iter().map(|a| subst_ty(a, subst)).collect())
        }
    }
}

fn subst_pattern_types(pat: &TypedPattern, subst: &HashMap<TypeVarId, Type>) -> TypedPattern {
    let ty = subst_ty(&pat.ty, subst);
    let kind = match &pat.kind {
        TypedPatternKind::Tuple(subs) => {
            TypedPatternKind::Tuple(subs.iter().map(|p| subst_pattern_types(p, subst)).collect())
        }
        TypedPatternKind::Record {
            record_name,
            type_args,
            args,
        } => TypedPatternKind::Record {
            record_name: record_name.clone(),
            type_args: type_args.iter().map(|t| subst_ty(t, subst)).collect(),
            args: args.iter().map(|p| subst_pattern_types(p, subst)).collect(),
        },
        TypedPatternKind::Variant {
            adt_name,
            variant_idx,
            type_args,
            args,
        } => TypedPatternKind::Variant {
            adt_name: adt_name.clone(),
            variant_idx: *variant_idx,
            type_args: type_args.iter().map(|t| subst_ty(t, subst)).collect(),
            args: args.iter().map(|p| subst_pattern_types(p, subst)).collect(),
        },
        other => other.clone(),
    };
    TypedPattern {
        kind,
        ty,
        span: pat.span,
    }
}

fn subst_expr_types(expr: &TypedExpr, subst: &HashMap<TypeVarId, Type>) -> TypedExpr {
    if subst.is_empty() {
        return expr.clone();
    }
    let ty = subst_ty(&expr.ty, subst);
    let kind = match &expr.kind {
        TypedExprKind::DefnRef { name, type_args } => TypedExprKind::DefnRef {
            name: name.clone(),
            type_args: type_args.iter().map(|t| subst_ty(t, subst)).collect(),
        },
        TypedExprKind::SpecRef { name, type_args } => TypedExprKind::SpecRef {
            name: name.clone(),
            type_args: type_args.iter().map(|t| subst_ty(t, subst)).collect(),
        },
        TypedExprKind::BuiltinRef { builtin, type_args } => TypedExprKind::BuiltinRef {
            builtin: *builtin,
            type_args: type_args.iter().map(|t| subst_ty(t, subst)).collect(),
        },
        TypedExprKind::RecordCtorRef {
            record_name,
            type_args,
        } => TypedExprKind::RecordCtorRef {
            record_name: record_name.clone(),
            type_args: type_args.iter().map(|t| subst_ty(t, subst)).collect(),
        },
        TypedExprKind::VariantCtorRef {
            adt_name,
            variant_idx,
            variant_name,
            type_args,
        } => TypedExprKind::VariantCtorRef {
            adt_name: adt_name.clone(),
            variant_idx: *variant_idx,
            variant_name: variant_name.clone(),
            type_args: type_args.iter().map(|t| subst_ty(t, subst)).collect(),
        },
        TypedExprKind::Tuple(es) => {
            TypedExprKind::Tuple(es.iter().map(|e| subst_expr_types(e, subst)).collect())
        }
        TypedExprKind::Array(es) => {
            TypedExprKind::Array(es.iter().map(|e| subst_expr_types(e, subst)).collect())
        }
        TypedExprKind::Do(es) => {
            TypedExprKind::Do(es.iter().map(|e| subst_expr_types(e, subst)).collect())
        }
        TypedExprKind::TupleGet { target, index } => TypedExprKind::TupleGet {
            target: Box::new(subst_expr_types(target, subst)),
            index: *index,
        },
        TypedExprKind::RecordGet {
            target,
            record_name,
            type_args,
            field_index,
        } => TypedExprKind::RecordGet {
            target: Box::new(subst_expr_types(target, subst)),
            record_name: record_name.clone(),
            type_args: type_args.iter().map(|t| subst_ty(t, subst)).collect(),
            field_index: *field_index,
        },
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => TypedExprKind::If {
            cond: Box::new(subst_expr_types(cond, subst)),
            then_br: Box::new(subst_expr_types(then_br, subst)),
            else_br: Box::new(subst_expr_types(else_br, subst)),
        },
        TypedExprKind::Match { scrutinee, arms } => TypedExprKind::Match {
            scrutinee: Box::new(subst_expr_types(scrutinee, subst)),
            arms: arms
                .iter()
                .map(|arm| crate::typecheck::TypedMatchArm {
                    pattern: subst_pattern_types(&arm.pattern, subst),
                    body: arm
                        .body
                        .iter()
                        .map(|e| subst_expr_types(e, subst))
                        .collect(),
                    span: arm.span,
                })
                .collect(),
        },
        TypedExprKind::Let { bindings, body } => TypedExprKind::Let {
            bindings: bindings
                .iter()
                .map(|(n, t, v)| (n.clone(), subst_ty(t, subst), subst_expr_types(v, subst)))
                .collect(),
            body: body.iter().map(|e| subst_expr_types(e, subst)).collect(),
        },
        TypedExprKind::LetGhost { bindings, body } => TypedExprKind::LetGhost {
            bindings: bindings
                .iter()
                .map(|(n, t, v)| (n.clone(), subst_ty(t, subst), subst_expr_types(v, subst)))
                .collect(),
            body: body.iter().map(|e| subst_expr_types(e, subst)).collect(),
        },
        TypedExprKind::Ghost(inner) => {
            TypedExprKind::Ghost(Box::new(subst_expr_types(inner, subst)))
        }
        TypedExprKind::LetRec { bindings, body } => TypedExprKind::LetRec {
            bindings: bindings
                .iter()
                .map(|b| {
                    let mut nb = b.clone();
                    nb.fn_ty = subst_ty(&b.fn_ty, subst);
                    nb.params = b
                        .params
                        .iter()
                        .map(|(n, t)| (n.clone(), subst_ty(t, subst)))
                        .collect();
                    nb.ret_ty = subst_ty(&b.ret_ty, subst);
                    nb.body = b.body.iter().map(|e| subst_expr_types(e, subst)).collect();
                    nb
                })
                .collect(),
            body: body.iter().map(|e| subst_expr_types(e, subst)).collect(),
        },
        TypedExprKind::Fn {
            params,
            ret_ty,
            body,
        } => TypedExprKind::Fn {
            params: params
                .iter()
                .map(|(n, t)| (n.clone(), subst_ty(t, subst)))
                .collect(),
            ret_ty: subst_ty(ret_ty, subst),
            body: body.iter().map(|e| subst_expr_types(e, subst)).collect(),
        },
        TypedExprKind::Call { callee, args } => TypedExprKind::Call {
            callee: Box::new(subst_expr_types(callee, subst)),
            args: args.iter().map(|a| subst_expr_types(a, subst)).collect(),
        },
        TypedExprKind::Implies { lhs, rhs } => TypedExprKind::Implies {
            lhs: Box::new(subst_expr_types(lhs, subst)),
            rhs: Box::new(subst_expr_types(rhs, subst)),
        },
        TypedExprKind::Iff { lhs, rhs } => TypedExprKind::Iff {
            lhs: Box::new(subst_expr_types(lhs, subst)),
            rhs: Box::new(subst_expr_types(rhs, subst)),
        },
        TypedExprKind::Forall { binders, body } => TypedExprKind::Forall {
            binders: binders
                .iter()
                .map(|(n, t)| (n.clone(), subst_ty(t, subst)))
                .collect(),
            body: Box::new(subst_expr_types(body, subst)),
        },
        TypedExprKind::Exists { binders, body } => TypedExprKind::Exists {
            binders: binders
                .iter()
                .map(|(n, t)| (n.clone(), subst_ty(t, subst)))
                .collect(),
            body: Box::new(subst_expr_types(body, subst)),
        },
        other => other.clone(),
    };
    TypedExpr {
        kind,
        ty,
        span: expr.span,
    }
}

fn wrap_with_contract(
    contract: TypedContract,
    body: Vec<TypedExpr>,
    ret_ty: &Type,
    span: Span,
    owner: &str,
    ghost_vars: &HashSet<String>,
    ctx: &InstrumentCtx,
) -> Result<Vec<TypedExpr>, CompileError> {
    if contract.requires.is_empty() && contract.ensures.is_empty() {
        return Ok(body);
    }

    let mut out = Vec::new();
    for req in contract.requires {
        if let Some(reason) = non_executable_reason(&req, ghost_vars, &ctx.record_ghosts) {
            if ctx.strict {
                return Err(CompileError::new(
                    "contracts",
                    format!(
                        "non-executable `requires` clause in `{owner}` cannot be checked under `--check-contracts=strict` ({reason})"
                    ),
                    req.span,
                ));
            }
            eprintln!("warning: skipping non-executable `requires` clause in `{owner}` ({reason})");
            continue;
        }
        out.push(make_assert(lower_executable_spec_expr(req)));
    }

    let mut compiled_ensures: Vec<(Option<String>, Vec<TypedExpr>, Span)> = Vec::new();
    for ens in contract.ensures {
        let mut asserts = Vec::new();
        for e in ens.exprs {
            if let Some(reason) = non_executable_reason(&e, ghost_vars, &ctx.record_ghosts) {
                if ctx.strict {
                    return Err(CompileError::new(
                        "contracts",
                        format!(
                            "non-executable `ensures` clause in `{owner}` cannot be checked under `--check-contracts=strict` ({reason})"
                        ),
                        e.span,
                    ));
                }
                eprintln!(
                    "warning: skipping non-executable `ensures` clause in `{owner}` ({reason})"
                );
                continue;
            }
            asserts.push(make_assert(lower_executable_spec_expr(e)));
        }
        if !asserts.is_empty() {
            compiled_ensures.push((ens.ret_binder, asserts, ens.span));
        }
    }

    if compiled_ensures.is_empty() {
        out.extend(body);
        return Ok(out);
    }

    let body_expr = if body.len() == 1 {
        body.into_iter().next().unwrap()
    } else {
        TypedExpr {
            kind: TypedExprKind::Do(body),
            ty: ret_ty.clone(),
            span,
        }
    };

    let mut let_body = Vec::new();
    for (ret_binder, asserts, ens_span) in compiled_ensures {
        if let Some(rb) = ret_binder {
            let_body.push(TypedExpr {
                kind: TypedExprKind::Let {
                    bindings: vec![(
                        rb,
                        ret_ty.clone(),
                        TypedExpr {
                            kind: TypedExprKind::LocalVar(CONTRACT_RET_VAR.to_string()),
                            ty: ret_ty.clone(),
                            span: ens_span,
                        },
                    )],
                    body: asserts,
                },
                ty: Type::Prim(PrimType::Unit),
                span: ens_span,
            });
        } else {
            let_body.extend(asserts);
        }
    }

    let_body.push(TypedExpr {
        kind: TypedExprKind::LocalVar(CONTRACT_RET_VAR.to_string()),
        ty: ret_ty.clone(),
        span,
    });

    out.push(TypedExpr {
        kind: TypedExprKind::Let {
            bindings: vec![(CONTRACT_RET_VAR.to_string(), ret_ty.clone(), body_expr)],
            body: let_body,
        },
        ty: ret_ty.clone(),
        span,
    });
    Ok(out)
}

/// Returns `Some(reason)` if `expr` cannot be lowered to a runtime assertion under `--check-contracts`.
pub(crate) fn non_executable_reason(
    expr: &TypedExpr,
    ghost_vars: &HashSet<String>,
    record_ghosts: &HashMap<String, Vec<bool>>,
) -> Option<&'static str> {
    if type_contains_spec_int(&expr.ty) {
        return Some("uses mathematical `int`");
    }
    match &expr.kind {
        TypedExprKind::Forall { .. } => Some("uses `forall` quantifier"),
        TypedExprKind::Exists { .. } => Some("uses `exists` quantifier"),
        TypedExprKind::SpecRef { .. } => Some("calls `defspec` specification function"),
        TypedExprKind::Ghost(_) | TypedExprKind::LetGhost { .. } => {
            Some("uses erased `ghost` expression")
        }
        TypedExprKind::LocalVar(name) => {
            if ghost_vars.contains(name) {
                Some("references erased ghost variable")
            } else {
                None
            }
        }
        TypedExprKind::BuiltinRef { builtin, type_args } => {
            if is_spec_only_builtin(*builtin) {
                Some("calls spec-only integer built-in")
            } else if type_args.iter().any(type_contains_spec_int) {
                Some("uses mathematical `int`")
            } else {
                None
            }
        }
        TypedExprKind::DefnRef { type_args, .. }
        | TypedExprKind::RecordCtorRef { type_args, .. }
        | TypedExprKind::VariantCtorRef { type_args, .. } => {
            if type_args.iter().any(type_contains_spec_int) {
                Some("uses mathematical `int`")
            } else {
                None
            }
        }
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::StrLit(_)
        | TypedExprKind::NilLit => None,
        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) | TypedExprKind::Do(elems) => {
            elems
                .iter()
                .find_map(|e| non_executable_reason(e, ghost_vars, record_ghosts))
        }
        TypedExprKind::TupleGet { target, .. } => {
            non_executable_reason(target, ghost_vars, record_ghosts)
        }
        TypedExprKind::RecordGet {
            target,
            record_name,
            field_index,
            ..
        } => {
            if record_ghosts
                .get(record_name)
                .and_then(|m| m.get(*field_index))
                .copied()
                .unwrap_or(false)
            {
                return Some("accesses erased ghost record field");
            }
            non_executable_reason(target, ghost_vars, record_ghosts)
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => non_executable_reason(cond, ghost_vars, record_ghosts)
            .or_else(|| non_executable_reason(then_br, ghost_vars, record_ghosts))
            .or_else(|| non_executable_reason(else_br, ghost_vars, record_ghosts)),
        TypedExprKind::Match { scrutinee, arms } => {
            non_executable_reason(scrutinee, ghost_vars, record_ghosts).or_else(|| {
                arms.iter().find_map(|arm| {
                    arm.body
                        .iter()
                        .find_map(|e| non_executable_reason(e, ghost_vars, record_ghosts))
                })
            })
        }
        TypedExprKind::Let { bindings, body } => bindings
            .iter()
            .find_map(|(_, ty, val)| {
                if type_contains_spec_int(ty) {
                    Some("uses mathematical `int`")
                } else {
                    non_executable_reason(val, ghost_vars, record_ghosts)
                }
            })
            .or_else(|| {
                body.iter()
                    .find_map(|e| non_executable_reason(e, ghost_vars, record_ghosts))
            }),
        TypedExprKind::LetRec { bindings, body } => bindings
            .iter()
            .find_map(|b| {
                b.body
                    .iter()
                    .find_map(|e| non_executable_reason(e, ghost_vars, record_ghosts))
            })
            .or_else(|| {
                body.iter()
                    .find_map(|e| non_executable_reason(e, ghost_vars, record_ghosts))
            }),
        TypedExprKind::Fn { body, .. } => body
            .iter()
            .find_map(|e| non_executable_reason(e, ghost_vars, record_ghosts)),
        TypedExprKind::Call { callee, args } => {
            non_executable_reason(callee, ghost_vars, record_ghosts).or_else(|| {
                args.iter()
                    .find_map(|a| non_executable_reason(a, ghost_vars, record_ghosts))
            })
        }
        TypedExprKind::Implies { lhs, rhs } | TypedExprKind::Iff { lhs, rhs } => {
            non_executable_reason(lhs, ghost_vars, record_ghosts)
                .or_else(|| non_executable_reason(rhs, ghost_vars, record_ghosts))
        }
    }
}

/// Lowers executable spec connectives (`==>`, `<=>`) into standard runtime `TypedExpr`s.
pub(crate) fn lower_executable_spec_expr(expr: TypedExpr) -> TypedExpr {
    let span = expr.span;
    let ty = expr.ty;
    let kind = match expr.kind {
        TypedExprKind::Implies { lhs, rhs } => TypedExprKind::If {
            cond: Box::new(lower_executable_spec_expr(*lhs)),
            then_br: Box::new(lower_executable_spec_expr(*rhs)),
            else_br: Box::new(TypedExpr {
                kind: TypedExprKind::BoolLit(true),
                ty: Type::Prim(PrimType::Bool),
                span,
            }),
        },
        TypedExprKind::Iff { lhs, rhs } => TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin: Builtin::Eq,
                    type_args: vec![Type::Prim(PrimType::Bool)],
                },
                ty: Type::Func(
                    vec![Type::Prim(PrimType::Bool), Type::Prim(PrimType::Bool)],
                    Box::new(Type::Prim(PrimType::Bool)),
                ),
                span,
            }),
            args: vec![
                lower_executable_spec_expr(*lhs),
                lower_executable_spec_expr(*rhs),
            ],
        },
        TypedExprKind::Tuple(elems) => {
            TypedExprKind::Tuple(elems.into_iter().map(lower_executable_spec_expr).collect())
        }
        TypedExprKind::Array(elems) => {
            TypedExprKind::Array(elems.into_iter().map(lower_executable_spec_expr).collect())
        }
        TypedExprKind::Do(elems) => {
            TypedExprKind::Do(elems.into_iter().map(lower_executable_spec_expr).collect())
        }
        TypedExprKind::TupleGet { target, index } => TypedExprKind::TupleGet {
            target: Box::new(lower_executable_spec_expr(*target)),
            index,
        },
        TypedExprKind::RecordGet {
            target,
            record_name,
            type_args,
            field_index,
        } => TypedExprKind::RecordGet {
            target: Box::new(lower_executable_spec_expr(*target)),
            record_name,
            type_args,
            field_index,
        },
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => TypedExprKind::If {
            cond: Box::new(lower_executable_spec_expr(*cond)),
            then_br: Box::new(lower_executable_spec_expr(*then_br)),
            else_br: Box::new(lower_executable_spec_expr(*else_br)),
        },
        TypedExprKind::Match { scrutinee, arms } => TypedExprKind::Match {
            scrutinee: Box::new(lower_executable_spec_expr(*scrutinee)),
            arms: arms
                .into_iter()
                .map(|mut arm| {
                    arm.body = arm
                        .body
                        .into_iter()
                        .map(lower_executable_spec_expr)
                        .collect();
                    arm
                })
                .collect(),
        },
        TypedExprKind::Let { bindings, body } => TypedExprKind::Let {
            bindings: bindings
                .into_iter()
                .map(|(n, t, v)| (n, t, lower_executable_spec_expr(v)))
                .collect(),
            body: body.into_iter().map(lower_executable_spec_expr).collect(),
        },
        TypedExprKind::LetRec { bindings, body } => TypedExprKind::LetRec {
            bindings: bindings
                .into_iter()
                .map(|mut b| {
                    b.body = b.body.into_iter().map(lower_executable_spec_expr).collect();
                    b
                })
                .collect(),
            body: body.into_iter().map(lower_executable_spec_expr).collect(),
        },
        TypedExprKind::Fn {
            params,
            ret_ty,
            body,
        } => TypedExprKind::Fn {
            params,
            ret_ty,
            body: body.into_iter().map(lower_executable_spec_expr).collect(),
        },
        TypedExprKind::Call { callee, args } => TypedExprKind::Call {
            callee: Box::new(lower_executable_spec_expr(*callee)),
            args: args.into_iter().map(lower_executable_spec_expr).collect(),
        },
        other => other,
    };
    TypedExpr { kind, ty, span }
}

pub(crate) fn make_assert(cond: TypedExpr) -> TypedExpr {
    let span = cond.span;
    TypedExpr {
        kind: TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin: Builtin::Assert,
                    type_args: vec![],
                },
                ty: Type::Func(
                    vec![Type::Prim(PrimType::Bool)],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                span,
            }),
            args: vec![cond],
        },
        ty: Type::Prim(PrimType::Unit),
        span,
    }
}
