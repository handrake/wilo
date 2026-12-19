use std::collections::{HashMap, HashSet};

use crate::ast::PrimType;
use crate::span::{CompileError, Span};
use crate::typecheck::{Builtin, TypedContract, TypedExpr, TypedExprKind, TypedProgram};
use crate::types::Type;

use super::spec_check::{is_spec_only_builtin, type_contains_spec_int};

const CONTRACT_RET_VAR: &str = "__wilo_contract_ret";

/// Instruments executable `requires` and `ensures` contracts into runtime assertions
/// when `VerifyMode::CheckContracts` is enabled (RFC-14 Section 4.1, RFC-15 Section 4.1).
pub fn instrument_contracts(program: &mut TypedProgram, strict: bool) -> Result<(), CompileError> {
    let record_ghosts: HashMap<String, Vec<bool>> = program
        .records
        .iter()
        .map(|(k, r)| (k.clone(), r.ghost_fields.clone()))
        .collect();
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
            instrument_expr(expr, &ghost_params, &record_ghosts, strict)?;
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
            &record_ghosts,
            strict,
        )?;
    }
    Ok(())
}

fn instrument_expr(
    expr: &mut TypedExpr,
    ghost_vars: &HashSet<String>,
    record_ghosts: &HashMap<String, Vec<bool>>,
    strict: bool,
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
                instrument_expr(e, ghost_vars, record_ghosts, strict)?;
            }
            Ok(())
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            instrument_expr(target, ghost_vars, record_ghosts, strict)
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            instrument_expr(cond, ghost_vars, record_ghosts, strict)?;
            instrument_expr(then_br, ghost_vars, record_ghosts, strict)?;
            instrument_expr(else_br, ghost_vars, record_ghosts, strict)
        }
        TypedExprKind::Match { scrutinee, arms } => {
            instrument_expr(scrutinee, ghost_vars, record_ghosts, strict)?;
            for arm in arms {
                for e in &mut arm.body {
                    instrument_expr(e, ghost_vars, record_ghosts, strict)?;
                }
            }
            Ok(())
        }
        TypedExprKind::Let { bindings, body } => {
            for (_, _, val) in bindings {
                instrument_expr(val, ghost_vars, record_ghosts, strict)?;
            }
            for e in body {
                instrument_expr(e, ghost_vars, record_ghosts, strict)?;
            }
            Ok(())
        }
        TypedExprKind::LetRec { bindings, body } => {
            for b in bindings {
                for e in &mut b.body {
                    instrument_expr(e, ghost_vars, record_ghosts, strict)?;
                }
                let contract = std::mem::take(&mut b.contract);
                let ret_ty = b.ret_ty.clone();
                let b_body = std::mem::take(&mut b.body);
                let b_name = b.name.clone();
                b.body = wrap_with_contract(
                    contract,
                    b_body,
                    &ret_ty,
                    b.span,
                    &b_name,
                    ghost_vars,
                    record_ghosts,
                    strict,
                )?;
            }
            for e in body {
                instrument_expr(e, ghost_vars, record_ghosts, strict)?;
            }
            Ok(())
        }
        TypedExprKind::Fn { body, .. } => {
            for e in body {
                instrument_expr(e, ghost_vars, record_ghosts, strict)?;
            }
            Ok(())
        }
        TypedExprKind::Call { callee, args } => {
            instrument_expr(callee, ghost_vars, record_ghosts, strict)?;
            for a in args {
                instrument_expr(a, ghost_vars, record_ghosts, strict)?;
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
                instrument_expr(e, &inner_ghosts, record_ghosts, strict)?;
            }
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn wrap_with_contract(
    contract: TypedContract,
    body: Vec<TypedExpr>,
    ret_ty: &Type,
    span: Span,
    owner: &str,
    ghost_vars: &HashSet<String>,
    record_ghosts: &HashMap<String, Vec<bool>>,
    strict: bool,
) -> Result<Vec<TypedExpr>, CompileError> {
    if contract.requires.is_empty() && contract.ensures.is_empty() {
        return Ok(body);
    }

    let mut out = Vec::new();
    for req in contract.requires {
        if let Some(reason) = non_executable_reason(&req, ghost_vars, record_ghosts) {
            if strict {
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
            if let Some(reason) = non_executable_reason(&e, ghost_vars, record_ghosts) {
                if strict {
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

/// Lowers executable spec connectives (`==>`, `<=>`) into standard runtime `TypedExpr`s:
/// - `(==> p q)` -> `(if p q true)` (preserving short-circuiting)
/// - `(<=> p q)` -> `(= p q)`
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
