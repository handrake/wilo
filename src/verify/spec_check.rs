use crate::ast::PrimType;
use crate::scope::ScopeMap;
use crate::span::{CompileError, Span};
use crate::typecheck::{
    Builtin, TypedContract, TypedExpr, TypedExprKind, TypedPattern, TypedPatternKind, TypedProgram,
};
use crate::types::Type;

/// Evaluation context separating executable runtime code from erased specifications (RFC-15/16).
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

/// Enforces RFC-15 specification isolation and RFC-16 ghost non-interference across `TypedProgram`.
///
/// Runs unconditionally in `Erased`, `CheckContracts`, and `Verify` modes so spec/ghost leaks
/// into runtime code are always rejected at compile time.
pub fn check_specs(program: &TypedProgram) -> Result<(), CompileError> {
    // 1. No `PrimType::SpecInt` in non-ghost record or ADT fields.
    for rec in program.records.values() {
        for ((fname, fty), &is_ghost) in rec.fields.iter().zip(rec.ghost_fields.iter()) {
            if !is_ghost && type_contains_spec_int(fty) {
                return Err(CompileError::new(
                    "spec",
                    format!(
                        "spec-only type `int` cannot appear in runtime record field `{}.{fname}` (annotate with `^(ghost int)` if ghost)",
                        rec.name
                    ),
                    rec.span,
                ));
            }
        }
    }
    for adt in program.adts.values() {
        for variant in &adt.variants {
            for (fty, &is_ghost) in variant.fields.iter().zip(variant.ghost_fields.iter()) {
                if !is_ghost && type_contains_spec_int(fty) {
                    return Err(CompileError::new(
                        "spec",
                        format!(
                            "spec-only type `int` cannot appear in runtime ADT variant `{}.{}` (annotate with `^(ghost int)` if ghost)",
                            adt.name, variant.name
                        ),
                        adt.span,
                    ));
                }
            }
        }
    }

    // 2. Check all `defspec` bodies in `ExprContext::Spec`.
    for name in &program.spec_order {
        let spec = &program.specs[name];
        let mut ghost_vars: ScopeMap<String, bool> = ScopeMap::new();
        check_body_exprs(program, &spec.body, ExprContext::Spec, &mut ghost_vars)?;
    }

    // 3. Check every top-level `defn`: non-ghost signature/body in Runtime, contracts & ghost args in Spec.
    for name in &program.defn_order {
        let defn = &program.defns[name];
        let mut ghost_vars: ScopeMap<String, bool> = ScopeMap::new();
        for ((pname, pty), &is_ghost) in defn.params.iter().zip(defn.ghost_params.iter()) {
            if is_ghost {
                ghost_vars.insert(pname.clone(), true);
            } else if type_contains_spec_int(pty) {
                return Err(CompileError::new(
                    "spec",
                    format!(
                        "spec-only type `int` cannot appear in runtime parameter `{pname}` of `defn {name}` (annotate with `^(ghost int)` if ghost)"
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

        check_contract_specs(program, &defn.contract, &mut ghost_vars)?;
        check_body_exprs(program, &defn.body, ExprContext::Runtime, &mut ghost_vars)?;
    }
    Ok(())
}

fn check_contract_specs(
    program: &TypedProgram,
    contract: &TypedContract,
    ghost_vars: &mut ScopeMap<String, bool>,
) -> Result<(), CompileError> {
    for req in &contract.requires {
        check_expr(program, req, ExprContext::Spec, ghost_vars, false)?;
    }
    for ens in &contract.ensures {
        for e in &ens.exprs {
            check_expr(program, e, ExprContext::Spec, ghost_vars, false)?;
        }
    }
    Ok(())
}

fn check_body_exprs(
    program: &TypedProgram,
    exprs: &[TypedExpr],
    ctx: ExprContext,
    ghost_vars: &mut ScopeMap<String, bool>,
) -> Result<(), CompileError> {
    let last_idx = exprs.len().saturating_sub(1);
    for (idx, e) in exprs.iter().enumerate() {
        let is_discarded_stmt = idx < last_idx;
        check_expr(program, e, ctx, ghost_vars, is_discarded_stmt)?;
    }
    Ok(())
}

fn check_expr(
    program: &TypedProgram,
    expr: &TypedExpr,
    ctx: ExprContext,
    ghost_vars: &mut ScopeMap<String, bool>,
    allow_ghost_stmt: bool,
) -> Result<(), CompileError> {
    // Discarded `(ghost ...)` statement in Runtime position is erased to `nil`,
    // so its inner type may be `int` or any spec type.
    let is_erased_ghost_stmt = allow_ghost_stmt && matches!(expr.kind, TypedExprKind::Ghost(_));
    if ctx == ExprContext::Runtime && !is_erased_ghost_stmt && type_contains_spec_int(&expr.ty) {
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
        | TypedExprKind::NilLit => Ok(()),

        TypedExprKind::LocalVar(name) => {
            if ctx == ExprContext::Runtime && ghost_vars.get(name).copied().unwrap_or(false) {
                return Err(CompileError::new(
                    "spec",
                    format!("ghost value `{name}` cannot be used in runtime expression"),
                    expr.span,
                ));
            }
            Ok(())
        }

        TypedExprKind::DefnRef { name, type_args } => {
            if ctx == ExprContext::Runtime {
                if let Some(defn) = program.defns.get(name) {
                    if defn.ghost_params.iter().any(|&g| g) {
                        return Err(CompileError::new(
                            "spec",
                            format!(
                                "function `{name}` with `^(ghost ...)` parameters cannot be used as a first-class runtime value"
                            ),
                            expr.span,
                        ));
                    }
                }
                check_no_spec_int_args(type_args, expr.span)?;
            }
            Ok(())
        }

        TypedExprKind::SpecRef { name, .. } => {
            if ctx == ExprContext::Runtime {
                return Err(CompileError::new(
                    "spec",
                    format!("specification function `{name}` cannot be used in runtime code"),
                    expr.span,
                ));
            }
            Ok(())
        }

        TypedExprKind::RecordCtorRef {
            record_name,
            type_args,
        } => {
            if ctx == ExprContext::Runtime {
                if let Some(rec) = program.records.get(record_name) {
                    if rec.ghost_fields.iter().any(|&g| g) {
                        return Err(CompileError::new(
                            "spec",
                            format!(
                                "record constructor `{record_name}` with `^(ghost ...)` fields cannot be used as a first-class runtime value"
                            ),
                            expr.span,
                        ));
                    }
                }
                check_no_spec_int_args(type_args, expr.span)?;
            }
            Ok(())
        }

        TypedExprKind::VariantCtorRef {
            adt_name,
            variant_idx,
            variant_name,
            type_args,
        } => {
            if ctx == ExprContext::Runtime {
                if let Some(adt) = program.adts.get(adt_name) {
                    if adt.variants[*variant_idx].ghost_fields.iter().any(|&g| g) {
                        return Err(CompileError::new(
                            "spec",
                            format!(
                                "variant constructor `{variant_name}` with `^(ghost ...)` fields cannot be used as a first-class runtime value"
                            ),
                            expr.span,
                        ));
                    }
                }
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

        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) => {
            for e in elems {
                check_expr(program, e, ctx, ghost_vars, false)?;
            }
            Ok(())
        }

        TypedExprKind::Do(elems) => check_body_exprs(program, elems, ctx, ghost_vars),

        TypedExprKind::TupleGet { target, .. } => {
            check_expr(program, target, ctx, ghost_vars, false)
        }

        TypedExprKind::RecordGet {
            target,
            record_name,
            type_args,
            field_index,
        } => {
            if ctx == ExprContext::Runtime {
                if let Some(rec) = program.records.get(record_name) {
                    if rec.ghost_fields.get(*field_index).copied().unwrap_or(false) {
                        let fname = &rec.fields[*field_index].0;
                        return Err(CompileError::new(
                            "spec",
                            format!(
                                "ghost field `{record_name}.{fname}` cannot be accessed in runtime expression"
                            ),
                            expr.span,
                        ));
                    }
                }
                check_no_spec_int_args(type_args, expr.span)?;
            }
            check_expr(program, target, ctx, ghost_vars, false)
        }

        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            check_expr(program, cond, ctx, ghost_vars, false)?;
            check_expr(program, then_br, ctx, ghost_vars, false)?;
            check_expr(program, else_br, ctx, ghost_vars, false)
        }

        TypedExprKind::Match { scrutinee, arms } => {
            check_expr(program, scrutinee, ctx, ghost_vars, false)?;
            for arm in arms {
                let mut arm_ghosts = ghost_vars.enter();
                collect_pattern_ghost_binders(program, &arm.pattern, false, &mut arm_ghosts);
                check_body_exprs(program, &arm.body, ctx, &mut arm_ghosts)?;
            }
            Ok(())
        }

        TypedExprKind::Let { bindings, body } => {
            let mut inner_ghosts = ghost_vars.enter();
            for (name, ty, val) in bindings {
                if ctx == ExprContext::Runtime && type_contains_spec_int(ty) {
                    return Err(CompileError::new(
                        "spec",
                        format!("spec-only type `int` cannot be bound to runtime local `{name}`"),
                        val.span,
                    ));
                }
                check_expr(program, val, ctx, &mut inner_ghosts, false)?;
                // Shadowing a ghost name with a runtime let binding makes it non-ghost in inner scope.
                if ctx == ExprContext::Runtime {
                    inner_ghosts.insert(name.clone(), false);
                }
            }
            check_body_exprs(program, body, ctx, &mut inner_ghosts)
        }

        TypedExprKind::LetGhost { bindings, body } => {
            let mut inner_ghosts = ghost_vars.enter();
            for (name, _, val) in bindings {
                check_expr(program, val, ExprContext::Spec, &mut inner_ghosts, false)?;
                inner_ghosts.insert(name.clone(), true);
            }
            check_body_exprs(program, body, ctx, &mut inner_ghosts)
        }

        TypedExprKind::Ghost(inner) => {
            if ctx == ExprContext::Runtime && !allow_ghost_stmt {
                return Err(CompileError::new(
                    "spec",
                    "`(ghost ...)` cannot be used as a runtime value (only as a `^(ghost T)` argument or discarded statement)",
                    expr.span,
                ));
            }
            check_expr(program, inner, ExprContext::Spec, ghost_vars, false)
        }

        TypedExprKind::LetRec { bindings, body } => {
            let mut inner_ghosts = ghost_vars.enter();
            for b in bindings {
                if ctx == ExprContext::Runtime {
                    inner_ghosts.insert(b.name.clone(), false);
                }
            }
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
                let mut fn_ghosts = inner_ghosts.enter();
                for (pname, _) in &b.params {
                    fn_ghosts.insert(pname.clone(), false);
                }
                check_contract_specs(program, &b.contract, &mut fn_ghosts)?;
                check_body_exprs(program, &b.body, ctx, &mut fn_ghosts)?;
            }
            check_body_exprs(program, body, ctx, &mut inner_ghosts)
        }

        TypedExprKind::Fn { params, body, .. } => {
            let mut fn_ghosts = ghost_vars.enter();
            for (pname, _) in params {
                fn_ghosts.insert(pname.clone(), false);
            }
            check_body_exprs(program, body, ctx, &mut fn_ghosts)
        }

        TypedExprKind::Call { callee, args } => {
            // Direct calls to `defn`, record constructors, or variant constructors permit
            // `ExprContext::Spec` on ghost parameter/field positions.
            if ctx == ExprContext::Runtime {
                match &callee.kind {
                    TypedExprKind::DefnRef { name, type_args } => {
                        check_no_spec_int_args(type_args, callee.span)?;
                        let ghost_mask = program
                            .defns
                            .get(name)
                            .map(|d| d.ghost_params.as_slice())
                            .unwrap_or(&[]);
                        for (i, a) in args.iter().enumerate() {
                            let arg_ctx = if ghost_mask.get(i).copied().unwrap_or(false) {
                                ExprContext::Spec
                            } else {
                                ExprContext::Runtime
                            };
                            check_expr(program, a, arg_ctx, ghost_vars, false)?;
                        }
                        return Ok(());
                    }
                    TypedExprKind::RecordCtorRef {
                        record_name,
                        type_args,
                    } => {
                        check_no_spec_int_args(type_args, callee.span)?;
                        let ghost_mask = program
                            .records
                            .get(record_name)
                            .map(|r| r.ghost_fields.as_slice())
                            .unwrap_or(&[]);
                        for (i, a) in args.iter().enumerate() {
                            let arg_ctx = if ghost_mask.get(i).copied().unwrap_or(false) {
                                ExprContext::Spec
                            } else {
                                ExprContext::Runtime
                            };
                            check_expr(program, a, arg_ctx, ghost_vars, false)?;
                        }
                        return Ok(());
                    }
                    TypedExprKind::VariantCtorRef {
                        adt_name,
                        variant_idx,
                        type_args,
                        ..
                    } => {
                        check_no_spec_int_args(type_args, callee.span)?;
                        let ghost_mask = program
                            .adts
                            .get(adt_name)
                            .map(|a| a.variants[*variant_idx].ghost_fields.as_slice())
                            .unwrap_or(&[]);
                        for (i, a) in args.iter().enumerate() {
                            let arg_ctx = if ghost_mask.get(i).copied().unwrap_or(false) {
                                ExprContext::Spec
                            } else {
                                ExprContext::Runtime
                            };
                            check_expr(program, a, arg_ctx, ghost_vars, false)?;
                        }
                        return Ok(());
                    }
                    _ => {}
                }
            }

            check_expr(program, callee, ctx, ghost_vars, false)?;
            for a in args {
                check_expr(program, a, ctx, ghost_vars, false)?;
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
            check_expr(program, lhs, ExprContext::Spec, ghost_vars, false)?;
            check_expr(program, rhs, ExprContext::Spec, ghost_vars, false)
        }

        TypedExprKind::Iff { lhs, rhs } => {
            if ctx == ExprContext::Runtime {
                return Err(CompileError::new(
                    "spec",
                    "`<=>` is only allowed inside specification contexts (`requires`, `ensures`, `invariant`, `defspec`, `ghost`)",
                    expr.span,
                ));
            }
            check_expr(program, lhs, ExprContext::Spec, ghost_vars, false)?;
            check_expr(program, rhs, ExprContext::Spec, ghost_vars, false)
        }

        TypedExprKind::Forall { body, .. } => {
            if ctx == ExprContext::Runtime {
                return Err(CompileError::new(
                    "spec",
                    "`forall` is only allowed inside specification contexts (`requires`, `ensures`, `invariant`, `defspec`, `ghost`)",
                    expr.span,
                ));
            }
            check_expr(program, body, ExprContext::Spec, ghost_vars, false)
        }

        TypedExprKind::Exists { body, .. } => {
            if ctx == ExprContext::Runtime {
                return Err(CompileError::new(
                    "spec",
                    "`exists` is only allowed inside specification contexts (`requires`, `ensures`, `invariant`, `defspec`, `ghost`)",
                    expr.span,
                ));
            }
            check_expr(program, body, ExprContext::Spec, ghost_vars, false)
        }
    }
}

fn collect_pattern_ghost_binders(
    program: &TypedProgram,
    pat: &TypedPattern,
    in_ghost: bool,
    ghost_vars: &mut ScopeMap<String, bool>,
) {
    match &pat.kind {
        TypedPatternKind::Var(name) => {
            ghost_vars.insert(name.clone(), in_ghost);
        }
        TypedPatternKind::Tuple(subs) => {
            for p in subs {
                collect_pattern_ghost_binders(program, p, in_ghost, ghost_vars);
            }
        }
        TypedPatternKind::Record {
            record_name, args, ..
        } => {
            let mask = program
                .records
                .get(record_name)
                .map(|r| r.ghost_fields.as_slice())
                .unwrap_or(&[]);
            for (i, p) in args.iter().enumerate() {
                let is_g = in_ghost || mask.get(i).copied().unwrap_or(false);
                collect_pattern_ghost_binders(program, p, is_g, ghost_vars);
            }
        }
        TypedPatternKind::Variant {
            adt_name,
            variant_idx,
            args,
            ..
        } => {
            let mask = program
                .adts
                .get(adt_name)
                .map(|a| a.variants[*variant_idx].ghost_fields.as_slice())
                .unwrap_or(&[]);
            for (i, p) in args.iter().enumerate() {
                let is_g = in_ghost || mask.get(i).copied().unwrap_or(false);
                collect_pattern_ghost_binders(program, p, is_g, ghost_vars);
            }
        }
        TypedPatternKind::Wildcard
        | TypedPatternKind::IntLit(_)
        | TypedPatternKind::FloatLit(_)
        | TypedPatternKind::BoolLit(_)
        | TypedPatternKind::CharLit(_)
        | TypedPatternKind::StrLit(_)
        | TypedPatternKind::NilLit => {}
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
