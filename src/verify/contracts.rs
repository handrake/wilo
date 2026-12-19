use crate::ast::PrimType;
use crate::span::{CompileError, Span};
use crate::typecheck::{Builtin, TypedContract, TypedExpr, TypedExprKind, TypedProgram};
use crate::types::Type;

const CONTRACT_RET_VAR: &str = "__wilo_contract_ret";

/// Instruments executable `requires` and `ensures` contracts into runtime assertions
/// when `VerifyMode::CheckContracts` is enabled (RFC-14 Section 4.1).
pub fn instrument_contracts(program: &mut TypedProgram, _strict: bool) -> Result<(), CompileError> {
    for name in &program.defn_order {
        let defn = program.defns.get_mut(name).unwrap();
        for expr in &mut defn.body {
            instrument_expr(expr);
        }
        let contract = std::mem::take(&mut defn.contract);
        let ret_ty = defn.ret_ty.clone();
        let body = std::mem::take(&mut defn.body);
        defn.body = wrap_with_contract(contract, body, &ret_ty, defn.span);
    }
    Ok(())
}

fn instrument_expr(expr: &mut TypedExpr) {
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
        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) | TypedExprKind::Do(elems) => {
            for e in elems {
                instrument_expr(e);
            }
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            instrument_expr(target);
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            instrument_expr(cond);
            instrument_expr(then_br);
            instrument_expr(else_br);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            instrument_expr(scrutinee);
            for arm in arms {
                for e in &mut arm.body {
                    instrument_expr(e);
                }
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for (_, _, val) in bindings {
                instrument_expr(val);
            }
            for e in body {
                instrument_expr(e);
            }
        }
        TypedExprKind::LetRec { bindings, body } => {
            for b in bindings {
                for e in &mut b.body {
                    instrument_expr(e);
                }
                let contract = std::mem::take(&mut b.contract);
                let ret_ty = b.ret_ty.clone();
                let b_body = std::mem::take(&mut b.body);
                b.body = wrap_with_contract(contract, b_body, &ret_ty, b.span);
            }
            for e in body {
                instrument_expr(e);
            }
        }
        TypedExprKind::Fn { body, .. } => {
            for e in body {
                instrument_expr(e);
            }
        }
        TypedExprKind::Call { callee, args } => {
            instrument_expr(callee);
            for a in args {
                instrument_expr(a);
            }
        }
    }
}

fn wrap_with_contract(
    contract: TypedContract,
    body: Vec<TypedExpr>,
    ret_ty: &Type,
    span: Span,
) -> Vec<TypedExpr> {
    if contract.requires.is_empty() && contract.ensures.is_empty() {
        return body;
    }

    let mut out = Vec::new();
    for req in contract.requires {
        out.push(make_assert(req));
    }

    if contract.ensures.is_empty() {
        // Keep body expressions directly at the end so tail calls remain in tail position.
        out.extend(body);
        return out;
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
    for ens in contract.ensures {
        if let Some(ret_binder) = ens.ret_binder {
            let mut clause_asserts: Vec<TypedExpr> =
                ens.exprs.into_iter().map(make_assert).collect();
            if clause_asserts.is_empty() {
                continue;
            }
            let_body.push(TypedExpr {
                kind: TypedExprKind::Let {
                    bindings: vec![(
                        ret_binder,
                        ret_ty.clone(),
                        TypedExpr {
                            kind: TypedExprKind::LocalVar(CONTRACT_RET_VAR.to_string()),
                            ty: ret_ty.clone(),
                            span: ens.span,
                        },
                    )],
                    body: std::mem::take(&mut clause_asserts),
                },
                ty: Type::Prim(PrimType::Unit),
                span: ens.span,
            });
        } else {
            for e in ens.exprs {
                let_body.push(make_assert(e));
            }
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
    out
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
