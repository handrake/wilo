use crate::typecheck::{TypedExpr, TypedExprKind, TypedProgram};

/// Erases all specification-only constructs from `TypedProgram` prior to lowering.
///
/// Architectural invariant (RFC-12): `src/lower/` and `src/emit_wat/` never inspect
/// contracts, data invariants, `defspec` items, logical connectives, mathematical `int`,
/// or `ghost` / `let-ghost` bindings.
pub fn erase_program(program: &mut TypedProgram) {
    for defn in program.defns.values_mut() {
        defn.contract.requires.clear();
        defn.contract.ensures.clear();
        for expr in &mut defn.body {
            erase_expr(expr);
        }
    }
}

fn erase_expr(expr: &mut TypedExpr) {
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
                erase_expr(e);
            }
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            erase_expr(target);
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            erase_expr(cond);
            erase_expr(then_br);
            erase_expr(else_br);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            erase_expr(scrutinee);
            for arm in arms {
                for e in &mut arm.body {
                    erase_expr(e);
                }
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for (_, _, val) in bindings {
                erase_expr(val);
            }
            for e in body {
                erase_expr(e);
            }
        }
        TypedExprKind::LetRec { bindings, body } => {
            for b in bindings {
                b.contract.requires.clear();
                b.contract.ensures.clear();
                for e in &mut b.body {
                    erase_expr(e);
                }
            }
            for e in body {
                erase_expr(e);
            }
        }
        TypedExprKind::Fn { body, .. } => {
            for e in body {
                erase_expr(e);
            }
        }
        TypedExprKind::Call { callee, args } => {
            erase_expr(callee);
            for a in args {
                erase_expr(a);
            }
        }
        TypedExprKind::Implies { .. }
        | TypedExprKind::Iff { .. }
        | TypedExprKind::Forall { .. }
        | TypedExprKind::Exists { .. } => {}
    }
}
