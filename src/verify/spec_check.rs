use crate::ast::PrimType;
use crate::span::{CompileError, Span};
use crate::typecheck::{Builtin, TypedContract, TypedExpr, TypedExprKind, TypedProgram};
use crate::types::Type;

/// Evaluation context separating executable runtime code from erased specifications (RFC-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExprContext {
    Runtime,
    Spec,
}

/// Returns true if `builtin` is specification-only (never allowed in `ExprContext::Runtime`).
pub fn is_spec_only_builtin(builtin: Builtin) -> bool {
    matches!(
        builtin,
        Builtin::I32ToInt | Builtin::I64ToInt | Builtin::IntDiv | Builtin::IntMod
    )
}

/// Returns true if `ty` recursively contains `PrimType::SpecInt`.
pub fn type_contains_spec_int(ty: &Type) -> bool {
    match ty {
        Type::Prim(PrimType::SpecInt) => true,
        Type::Prim(_) | Type::Var(_) => false,
        Type::Array(elem) => type_contains_spec_int(elem),
        Type::Tuple(elems) | Type::Named(_, elems) => elems.iter().any(type_contains_spec_int),
        Type::Func(params, ret) => {
            params.iter().any(type_contains_spec_int) || type_contains_spec_int(ret)
        }
    }
}

/// Enforces RFC-15 specification isolation across the entire `TypedProgram`.
///
/// Runs in `Erased`, `CheckContracts`, and `Verify` modes so spec-to-runtime leaks
/// are always caught at compile time.
pub fn check_specs(program: &TypedProgram) -> Result<(), CompileError> {
    // 1. No `PrimType::SpecInt` in runtime record or ADT fields.
    for rec in program.records.values() {
        for (fname, fty) in &rec.fields {
            if type_contains_spec_int(fty) {
                return Err(CompileError::new(
                    "spec",
                    format!(
                        "spec-only type `int` cannot appear in runtime record field `{}.{fname}`",
                        rec.name
                    ),
                    rec.span,
                ));
            }
        }
    }
    for adt in program.adts.values() {
        for variant in &adt.variants {
            for fty in &variant.fields {
                if type_contains_spec_int(fty) {
                    return Err(CompileError::new(
                        "spec",
                        format!(
                            "spec-only type `int` cannot appear in runtime ADT variant `{}.{}`",
                            adt.name, variant.name
                        ),
                        adt.span,
                    ));
                }
            }
        }
    }

    // 2. Check every top-level `defn`: runtime signature/body in Runtime, contracts in Spec.
    for name in &program.defn_order {
        let defn = &program.defns[name];
        for (pname, pty) in &defn.params {
            if type_contains_spec_int(pty) {
                return Err(CompileError::new(
                    "spec",
                    format!(
                        "spec-only type `int` cannot appear in runtime parameter `{pname}` of `defn {name}`"
                    ),
                    defn.span,
                ));
            }
        }
        if type_contains_spec_int(&defn.ret_ty) {
            return Err(CompileError::new(
                "spec",
                format!("spec-only type `int` cannot appear in return type of `defn {name}`"),
                defn.span,
            ));
        }

        check_contract_specs(&defn.contract)?;
        for expr in &defn.body {
            check_expr(expr, ExprContext::Runtime)?;
        }
    }
    Ok(())
}

fn check_contract_specs(contract: &TypedContract) -> Result<(), CompileError> {
    for req in &contract.requires {
        check_expr(req, ExprContext::Spec)?;
    }
    for ens in &contract.ensures {
        for e in &ens.exprs {
            check_expr(e, ExprContext::Spec)?;
        }
    }
    Ok(())
}

fn check_expr(expr: &TypedExpr, ctx: ExprContext) -> Result<(), CompileError> {
    if ctx == ExprContext::Runtime && type_contains_spec_int(&expr.ty) {
        return Err(CompileError::new(
            "spec",
            format!(
                "spec-only type `int` cannot be used in runtime expression (found `{}`)",
                expr.ty
            ),
            expr.span,
        ));
    }

    match &expr.kind {
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::StrLit(_)
        | TypedExprKind::NilLit
        | TypedExprKind::LocalVar(_) => Ok(()),

        TypedExprKind::DefnRef { type_args, .. }
        | TypedExprKind::RecordCtorRef { type_args, .. }
        | TypedExprKind::VariantCtorRef { type_args, .. } => {
            if ctx == ExprContext::Runtime {
                check_no_spec_int_args(type_args, expr.span)?;
            }
            Ok(())
        }

        TypedExprKind::BuiltinRef { builtin, type_args } => {
            if ctx == ExprContext::Runtime {
                if is_spec_only_builtin(*builtin) {
                    return Err(CompileError::new(
                        "spec",
                        format!(
                            "spec-only built-in `{}` cannot be used in runtime code",
                            builtin.name()
                        ),
                        expr.span,
                    ));
                }
                check_no_spec_int_args(type_args, expr.span)?;
            }
            Ok(())
        }

        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) | TypedExprKind::Do(elems) => {
            for e in elems {
                check_expr(e, ctx)?;
            }
            Ok(())
        }

        TypedExprKind::TupleGet { target, .. } => check_expr(target, ctx),
        TypedExprKind::RecordGet {
            target, type_args, ..
        } => {
            if ctx == ExprContext::Runtime {
                check_no_spec_int_args(type_args, expr.span)?;
            }
            check_expr(target, ctx)
        }

        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            check_expr(cond, ctx)?;
            check_expr(then_br, ctx)?;
            check_expr(else_br, ctx)
        }

        TypedExprKind::Match { scrutinee, arms } => {
            check_expr(scrutinee, ctx)?;
            for arm in arms {
                for e in &arm.body {
                    check_expr(e, ctx)?;
                }
            }
            Ok(())
        }

        TypedExprKind::Let { bindings, body } => {
            for (name, ty, val) in bindings {
                if ctx == ExprContext::Runtime && type_contains_spec_int(ty) {
                    return Err(CompileError::new(
                        "spec",
                        format!("spec-only type `int` cannot be bound to runtime local `{name}`"),
                        val.span,
                    ));
                }
                check_expr(val, ctx)?;
            }
            for e in body {
                check_expr(e, ctx)?;
            }
            Ok(())
        }

        TypedExprKind::LetRec { bindings, body } => {
            for b in bindings {
                if ctx == ExprContext::Runtime && type_contains_spec_int(&b.fn_ty) {
                    return Err(CompileError::new(
                        "spec",
                        format!(
                            "spec-only type `int` cannot appear in runtime `letrec` binding `{}`",
                            b.name
                        ),
                        b.span,
                    ));
                }
                check_contract_specs(&b.contract)?;
                for e in &b.body {
                    check_expr(e, ctx)?;
                }
            }
            for e in body {
                check_expr(e, ctx)?;
            }
            Ok(())
        }

        TypedExprKind::Fn { body, .. } => {
            for e in body {
                check_expr(e, ctx)?;
            }
            Ok(())
        }

        TypedExprKind::Call { callee, args } => {
            check_expr(callee, ctx)?;
            for a in args {
                check_expr(a, ctx)?;
            }
            Ok(())
        }

        TypedExprKind::Implies { lhs, rhs } => {
            if ctx == ExprContext::Runtime {
                return Err(CompileError::new(
                    "spec",
                    "`==>` is only allowed inside specification contexts (`requires`, `ensures`, `invariant`, `defspec`, `ghost`)",
                    expr.span,
                ));
            }
            check_expr(lhs, ExprContext::Spec)?;
            check_expr(rhs, ExprContext::Spec)
        }

        TypedExprKind::Iff { lhs, rhs } => {
            if ctx == ExprContext::Runtime {
                return Err(CompileError::new(
                    "spec",
                    "`<=>` is only allowed inside specification contexts (`requires`, `ensures`, `invariant`, `defspec`, `ghost`)",
                    expr.span,
                ));
            }
            check_expr(lhs, ExprContext::Spec)?;
            check_expr(rhs, ExprContext::Spec)
        }

        TypedExprKind::Forall { body, .. } => {
            if ctx == ExprContext::Runtime {
                return Err(CompileError::new(
                    "spec",
                    "`forall` is only allowed inside specification contexts (`requires`, `ensures`, `invariant`, `defspec`, `ghost`)",
                    expr.span,
                ));
            }
            check_expr(body, ExprContext::Spec)
        }

        TypedExprKind::Exists { body, .. } => {
            if ctx == ExprContext::Runtime {
                return Err(CompileError::new(
                    "spec",
                    "`exists` is only allowed inside specification contexts (`requires`, `ensures`, `invariant`, `defspec`, `ghost`)",
                    expr.span,
                ));
            }
            check_expr(body, ExprContext::Spec)
        }
    }
}

fn check_no_spec_int_args(type_args: &[Type], span: Span) -> Result<(), CompileError> {
    for ta in type_args {
        if type_contains_spec_int(ta) {
            return Err(CompileError::new(
                "spec",
                format!("spec-only type `int` cannot instantiate runtime type argument `{ta}`"),
                span,
            ));
        }
    }
    Ok(())
}
