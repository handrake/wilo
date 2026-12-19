use std::collections::HashMap;
use std::fmt;

use crate::ast::PrimType;
use crate::span::Span;
use crate::typecheck::{Builtin, TypedExpr, TypedExprKind, TypedProgram};
use crate::types::{Constraint, Type, TypeVarId};

const I32_MAX: i128 = i32::MAX as i128;
const I32_MIN: i128 = i32::MIN as i128;
const I64_MIN: i128 = i64::MIN as i128;

/// Catalog of trap-freedom safety verification condition categories (RFC-18 Section 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SafetyReason {
    DivByZero,
    DivMinOverflow,
    RemByZero,
    InvalidUnicodeScalar,
    ArrayBounds,
    LengthOverflowI32Max,
    StrBounds,
    StrUtf8Boundary,
    BytesBounds,
    BytesInvalidUtf8,
    AssertFailed,
    ReachableUnreachable,
}

impl SafetyReason {
    pub fn as_str(self) -> &'static str {
        match self {
            SafetyReason::DivByZero => "div_by_zero",
            SafetyReason::DivMinOverflow => "div_min_overflow",
            SafetyReason::RemByZero => "rem_by_zero",
            SafetyReason::InvalidUnicodeScalar => "invalid_unicode_scalar",
            SafetyReason::ArrayBounds => "array_bounds",
            SafetyReason::LengthOverflowI32Max => "length_overflow_i32_max",
            SafetyReason::StrBounds => "str_bounds",
            SafetyReason::StrUtf8Boundary => "str_utf8_boundary",
            SafetyReason::BytesBounds => "bytes_bounds",
            SafetyReason::BytesInvalidUtf8 => "bytes_invalid_utf8",
            SafetyReason::AssertFailed => "assert",
            SafetyReason::ReachableUnreachable => "unreachable",
        }
    }
}

impl fmt::Display for SafetyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A single Safety Verification Condition (VC) for a potentially trapping operation (RFC-18).
#[derive(Debug, Clone)]
pub struct SafetyObligation {
    pub function: String,
    pub reason: SafetyReason,
    /// Spec-context boolean expression representing `PC ==> Guard` (or `Guard` if `PC` is empty).
    pub guard: TypedExpr,
    pub span: Span,
}

/// Collects all trap-freedom Safety VCs (and explicit `assert`/`unreachable` VCs)
/// for the named top-level `defn`, preserving branch path conditions (`if`).
pub fn collect_safety_obligations(program: &TypedProgram, fn_name: &str) -> Vec<SafetyObligation> {
    let Some(defn) = program.defns.get(fn_name) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut path_conds = Vec::new();
    for expr in &defn.body {
        collect_expr(
            fn_name,
            expr,
            &program.var_constraints,
            &mut path_conds,
            &mut out,
        );
    }
    out
}

fn collect_expr(
    fn_name: &str,
    expr: &TypedExpr,
    var_constraints: &HashMap<TypeVarId, Constraint>,
    path_conds: &mut Vec<TypedExpr>,
    out: &mut Vec<SafetyObligation>,
) {
    match &expr.kind {
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::StrLit(_)
        | TypedExprKind::NilLit
        | TypedExprKind::LocalVar(_)
        | TypedExprKind::DefnRef { .. }
        | TypedExprKind::SpecRef { .. }
        | TypedExprKind::BuiltinRef { .. }
        | TypedExprKind::RecordCtorRef { .. }
        | TypedExprKind::VariantCtorRef { .. } => {}

        TypedExprKind::Tuple(es) | TypedExprKind::Array(es) | TypedExprKind::Do(es) => {
            for e in es {
                collect_expr(fn_name, e, var_constraints, path_conds, out);
            }
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            collect_expr(fn_name, target, var_constraints, path_conds, out);
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_expr(fn_name, cond, var_constraints, path_conds, out);

            path_conds.push((**cond).clone());
            collect_expr(fn_name, then_br, var_constraints, path_conds, out);
            path_conds.pop();

            path_conds.push(mk_not((**cond).clone()));
            collect_expr(fn_name, else_br, var_constraints, path_conds, out);
            path_conds.pop();
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_expr(fn_name, scrutinee, var_constraints, path_conds, out);
            for arm in arms {
                for e in &arm.body {
                    collect_expr(fn_name, e, var_constraints, path_conds, out);
                }
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for (_, _, v) in bindings {
                collect_expr(fn_name, v, var_constraints, path_conds, out);
            }
            for e in body {
                collect_expr(fn_name, e, var_constraints, path_conds, out);
            }
        }
        TypedExprKind::LetGhost { body, .. } => {
            // Ghost bindings are erased at runtime and cannot trap in Wasm.
            for e in body {
                collect_expr(fn_name, e, var_constraints, path_conds, out);
            }
        }
        TypedExprKind::Ghost(_) => {}
        TypedExprKind::LetRec { bindings, body } => {
            for b in bindings {
                let mut fn_pc = Vec::new();
                for e in &b.body {
                    collect_expr(fn_name, e, var_constraints, &mut fn_pc, out);
                }
            }
            for e in body {
                collect_expr(fn_name, e, var_constraints, path_conds, out);
            }
        }
        TypedExprKind::Fn { body, .. } => {
            let mut fn_pc = Vec::new();
            for e in body {
                collect_expr(fn_name, e, var_constraints, &mut fn_pc, out);
            }
        }
        TypedExprKind::Implies { lhs, rhs } => {
            collect_expr(fn_name, lhs, var_constraints, path_conds, out);
            path_conds.push((**lhs).clone());
            collect_expr(fn_name, rhs, var_constraints, path_conds, out);
            path_conds.pop();
        }
        TypedExprKind::Iff { lhs, rhs } => {
            collect_expr(fn_name, lhs, var_constraints, path_conds, out);
            collect_expr(fn_name, rhs, var_constraints, path_conds, out);
        }
        TypedExprKind::Forall { body, .. } | TypedExprKind::Exists { body, .. } => {
            collect_expr(fn_name, body, var_constraints, path_conds, out);
        }
        TypedExprKind::Call { callee, args } => {
            collect_expr(fn_name, callee, var_constraints, path_conds, out);
            for a in args {
                collect_expr(fn_name, a, var_constraints, path_conds, out);
            }
            if let TypedExprKind::BuiltinRef { builtin, type_args } = &callee.kind {
                emit_builtin_safety(
                    fn_name,
                    *builtin,
                    type_args,
                    args,
                    expr.span,
                    var_constraints,
                    path_conds,
                    out,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_builtin_safety(
    fn_name: &str,
    builtin: Builtin,
    type_args: &[Type],
    args: &[TypedExpr],
    span: Span,
    var_constraints: &HashMap<TypeVarId, Constraint>,
    path_conds: &[TypedExpr],
    out: &mut Vec<SafetyObligation>,
) {
    let mut push = |reason: SafetyReason, guard: TypedExpr| {
        out.push(SafetyObligation {
            function: fn_name.to_string(),
            reason,
            guard: wrap_path_conds(path_conds, guard),
            span,
        });
    };

    match builtin {
        Builtin::Div => {
            let op_ty = type_args.first();
            let is_float = match op_ty {
                Some(Type::Prim(PrimType::F32 | PrimType::F64)) => true,
                Some(Type::Var(id)) => var_constraints.get(id) == Some(&Constraint::FLOAT),
                _ => false,
            };
            if !is_float && args.len() == 2 {
                let ty = args[0].ty.clone();
                let is_i32 = matches!(ty, Type::Prim(PrimType::I32));
                let zero = mk_int_lit(0, ty.clone(), span);
                let neg_one = mk_int_lit(-1, ty.clone(), span);
                let min_val = mk_int_lit(if is_i32 { I32_MIN } else { I64_MIN }, ty.clone(), span);
                push(
                    SafetyReason::DivByZero,
                    mk_cmp(Builtin::Ne, ty.clone(), args[1].clone(), zero, span),
                );
                let is_min_neg1 = mk_and(
                    mk_cmp(Builtin::Eq, ty.clone(), args[0].clone(), min_val, span),
                    mk_cmp(Builtin::Eq, ty, args[1].clone(), neg_one, span),
                    span,
                );
                push(SafetyReason::DivMinOverflow, mk_not(is_min_neg1));
            }
        }
        Builtin::Rem => {
            if args.len() == 2 {
                let ty = args[1].ty.clone();
                let zero = mk_int_lit(0, ty.clone(), span);
                push(
                    SafetyReason::RemByZero,
                    mk_cmp(Builtin::Ne, ty, args[1].clone(), zero, span),
                );
            }
        }
        Builtin::IntDiv => {
            if args.len() == 2 {
                let ty = Type::Prim(PrimType::SpecInt);
                let zero = mk_int_lit(0, ty.clone(), span);
                push(
                    SafetyReason::DivByZero,
                    mk_cmp(Builtin::Ne, ty, args[1].clone(), zero, span),
                );
            }
        }
        Builtin::IntMod => {
            if args.len() == 2 {
                let ty = Type::Prim(PrimType::SpecInt);
                let zero = mk_int_lit(0, ty.clone(), span);
                push(
                    SafetyReason::RemByZero,
                    mk_cmp(Builtin::Ne, ty, args[1].clone(), zero, span),
                );
            }
        }
        Builtin::I32ToChar => {
            if args.len() == 1 {
                let i32_ty = Type::Prim(PrimType::I32);
                let c = args[0].clone();
                let ge0 = mk_cmp(
                    Builtin::Le,
                    i32_ty.clone(),
                    mk_int_lit(0, i32_ty.clone(), span),
                    c.clone(),
                    span,
                );
                let le_max = mk_cmp(
                    Builtin::Le,
                    i32_ty.clone(),
                    c.clone(),
                    mk_int_lit(0x10FFFF, i32_ty.clone(), span),
                    span,
                );
                let is_surr = mk_and(
                    mk_cmp(
                        Builtin::Le,
                        i32_ty.clone(),
                        mk_int_lit(0xD800, i32_ty.clone(), span),
                        c.clone(),
                        span,
                    ),
                    mk_cmp(
                        Builtin::Le,
                        i32_ty.clone(),
                        c,
                        mk_int_lit(0xDFFF, i32_ty, span),
                        span,
                    ),
                    span,
                );
                push(
                    SafetyReason::InvalidUnicodeScalar,
                    mk_and(mk_and(ge0, le_max, span), mk_not(is_surr), span),
                );
            }
        }
        Builtin::ArrayMake | Builtin::ArrayInit => {
            if !args.is_empty() {
                let n = args[0].clone();
                push(
                    SafetyReason::LengthOverflowI32Max,
                    mk_nonneg_le_i32_max(n, span),
                );
            }
        }
        Builtin::ArrayGet | Builtin::ArraySet | Builtin::ArrayRemove => {
            if args.len() >= 2 {
                let len = mk_array_len(args[0].clone(), type_args.first().cloned(), span);
                push(
                    SafetyReason::ArrayBounds,
                    mk_in_bounds(args[1].clone(), len, false, span),
                );
            }
        }
        Builtin::ArrayInsert => {
            if args.len() >= 2 {
                let len = mk_array_len(args[0].clone(), type_args.first().cloned(), span);
                push(
                    SafetyReason::ArrayBounds,
                    mk_in_bounds(args[1].clone(), len.clone(), true, span),
                );
                push(
                    SafetyReason::LengthOverflowI32Max,
                    mk_len_plus_const_le_i32_max(len, 1, span),
                );
            }
        }
        Builtin::ArraySlice => {
            if args.len() == 3 {
                let len = mk_array_len(args[0].clone(), type_args.first().cloned(), span);
                push(
                    SafetyReason::ArrayBounds,
                    mk_slice_bounds(args[1].clone(), args[2].clone(), len, span),
                );
            }
        }
        Builtin::ArrayConcat => {
            if args.len() == 2 {
                let elem = type_args.first().cloned();
                let la = mk_array_len(args[0].clone(), elem.clone(), span);
                let lb = mk_array_len(args[1].clone(), elem, span);
                push(
                    SafetyReason::LengthOverflowI32Max,
                    mk_sum_le_i32_max(la, lb, span),
                );
            }
        }
        Builtin::ArrayPush => {
            if !args.is_empty() {
                let len = mk_array_len(args[0].clone(), type_args.first().cloned(), span);
                push(
                    SafetyReason::LengthOverflowI32Max,
                    mk_len_plus_const_le_i32_max(len, 1, span),
                );
            }
        }
        Builtin::StrByteAt => {
            if args.len() == 2 {
                let len = mk_unary_len(Builtin::StrLen, args[0].clone(), span);
                push(
                    SafetyReason::StrBounds,
                    mk_in_bounds(args[1].clone(), len, false, span),
                );
            }
        }
        Builtin::StrConcat => {
            if args.len() == 2 {
                let la = mk_unary_len(Builtin::StrLen, args[0].clone(), span);
                let lb = mk_unary_len(Builtin::StrLen, args[1].clone(), span);
                push(
                    SafetyReason::LengthOverflowI32Max,
                    mk_sum_le_i32_max(la, lb, span),
                );
            }
        }
        Builtin::StrSlice => {
            if args.len() == 3 {
                let s = args[0].clone();
                let lo = args[1].clone();
                let hi = args[2].clone();
                let len = mk_unary_len(Builtin::StrLen, s.clone(), span);
                push(
                    SafetyReason::StrBounds,
                    mk_slice_bounds(lo.clone(), hi.clone(), len.clone(), span),
                );
                let lo_ok = mk_utf8_boundary_guard(s.clone(), lo, len.clone(), span);
                let hi_ok = mk_utf8_boundary_guard(s, hi, len, span);
                push(SafetyReason::StrUtf8Boundary, mk_and(lo_ok, hi_ok, span));
            }
        }
        Builtin::BytesGet => {
            if args.len() == 2 {
                let len = mk_unary_len(Builtin::BytesLen, args[0].clone(), span);
                push(
                    SafetyReason::BytesBounds,
                    mk_in_bounds(args[1].clone(), len, false, span),
                );
            }
        }
        Builtin::BytesGetI32Le | Builtin::BytesGetI32Be => {
            if args.len() == 2 {
                let len = mk_unary_len(Builtin::BytesLen, args[0].clone(), span);
                push(
                    SafetyReason::BytesBounds,
                    mk_bytes_width_bounds(args[1].clone(), len, 4, span),
                );
            }
        }
        Builtin::BytesGetI64Le | Builtin::BytesGetI64Be => {
            if args.len() == 2 {
                let len = mk_unary_len(Builtin::BytesLen, args[0].clone(), span);
                push(
                    SafetyReason::BytesBounds,
                    mk_bytes_width_bounds(args[1].clone(), len, 8, span),
                );
            }
        }
        Builtin::BytesSlice => {
            if args.len() == 3 {
                let len = mk_unary_len(Builtin::BytesLen, args[0].clone(), span);
                push(
                    SafetyReason::BytesBounds,
                    mk_slice_bounds(args[1].clone(), args[2].clone(), len, span),
                );
            }
        }
        Builtin::BytesConcat => {
            if args.len() == 2 {
                let la = mk_unary_len(Builtin::BytesLen, args[0].clone(), span);
                let lb = mk_unary_len(Builtin::BytesLen, args[1].clone(), span);
                push(
                    SafetyReason::LengthOverflowI32Max,
                    mk_sum_le_i32_max(la, lb, span),
                );
            }
        }
        Builtin::BytesToStr => {
            if args.len() == 1 {
                let valid = TypedExpr {
                    kind: TypedExprKind::Call {
                        callee: Box::new(TypedExpr {
                            kind: TypedExprKind::BuiltinRef {
                                builtin: Builtin::BytesValidUtf8,
                                type_args: vec![],
                            },
                            ty: Type::Func(
                                vec![Type::Prim(PrimType::Bytes)],
                                Box::new(Type::Prim(PrimType::Bool)),
                            ),
                            span,
                        }),
                        args: vec![args[0].clone()],
                    },
                    ty: Type::Prim(PrimType::Bool),
                    span,
                };
                push(SafetyReason::BytesInvalidUtf8, valid);
            }
        }
        Builtin::Assert => {
            if args.len() == 1 {
                push(SafetyReason::AssertFailed, args[0].clone());
            }
        }
        Builtin::Unreachable => {
            push(
                SafetyReason::ReachableUnreachable,
                TypedExpr {
                    kind: TypedExprKind::BoolLit(false),
                    ty: Type::Prim(PrimType::Bool),
                    span,
                },
            );
        }
        // PureTotal & Effectful built-ins emit zero PurePartial safety VCs here.
        _ => {}
    }
}

fn wrap_path_conds(path_conds: &[TypedExpr], guard: TypedExpr) -> TypedExpr {
    let mut acc = guard;
    for pc in path_conds.iter().rev() {
        let span = pc.span.merge(acc.span);
        acc = TypedExpr {
            kind: TypedExprKind::Implies {
                lhs: Box::new(pc.clone()),
                rhs: Box::new(acc),
            },
            ty: Type::Prim(PrimType::Bool),
            span,
        };
    }
    acc
}

fn mk_int_lit(v: i128, ty: Type, span: Span) -> TypedExpr {
    TypedExpr {
        kind: TypedExprKind::IntLit(v),
        ty,
        span,
    }
}

fn mk_not(e: TypedExpr) -> TypedExpr {
    let span = e.span;
    TypedExpr {
        kind: TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin: Builtin::Not,
                    type_args: vec![],
                },
                ty: Type::Func(
                    vec![Type::Prim(PrimType::Bool)],
                    Box::new(Type::Prim(PrimType::Bool)),
                ),
                span,
            }),
            args: vec![e],
        },
        ty: Type::Prim(PrimType::Bool),
        span,
    }
}

fn mk_and(lhs: TypedExpr, rhs: TypedExpr, span: Span) -> TypedExpr {
    TypedExpr {
        kind: TypedExprKind::If {
            cond: Box::new(lhs),
            then_br: Box::new(rhs),
            else_br: Box::new(TypedExpr {
                kind: TypedExprKind::BoolLit(false),
                ty: Type::Prim(PrimType::Bool),
                span,
            }),
        },
        ty: Type::Prim(PrimType::Bool),
        span,
    }
}

fn mk_cmp(builtin: Builtin, op_ty: Type, lhs: TypedExpr, rhs: TypedExpr, span: Span) -> TypedExpr {
    TypedExpr {
        kind: TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin,
                    type_args: vec![op_ty.clone()],
                },
                ty: Type::Func(
                    vec![op_ty.clone(), op_ty],
                    Box::new(Type::Prim(PrimType::Bool)),
                ),
                span,
            }),
            args: vec![lhs, rhs],
        },
        ty: Type::Prim(PrimType::Bool),
        span,
    }
}

fn mk_i64_to_int(e: TypedExpr, span: Span) -> TypedExpr {
    TypedExpr {
        kind: TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin: Builtin::I64ToInt,
                    type_args: vec![],
                },
                ty: Type::Func(
                    vec![Type::Prim(PrimType::I64)],
                    Box::new(Type::Prim(PrimType::SpecInt)),
                ),
                span,
            }),
            args: vec![e],
        },
        ty: Type::Prim(PrimType::SpecInt),
        span,
    }
}

fn mk_spec_add(lhs: TypedExpr, rhs: TypedExpr, span: Span) -> TypedExpr {
    let int_ty = Type::Prim(PrimType::SpecInt);
    TypedExpr {
        kind: TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin: Builtin::Add,
                    type_args: vec![int_ty.clone()],
                },
                ty: Type::Func(
                    vec![int_ty.clone(), int_ty.clone()],
                    Box::new(int_ty.clone()),
                ),
                span,
            }),
            args: vec![lhs, rhs],
        },
        ty: int_ty,
        span,
    }
}

fn mk_nonneg_le_i32_max(n: TypedExpr, span: Span) -> TypedExpr {
    let i64_ty = Type::Prim(PrimType::I64);
    let ge0 = mk_cmp(
        Builtin::Le,
        i64_ty.clone(),
        mk_int_lit(0, i64_ty.clone(), span),
        n.clone(),
        span,
    );
    let le_max = mk_cmp(
        Builtin::Le,
        i64_ty.clone(),
        n,
        mk_int_lit(I32_MAX, i64_ty, span),
        span,
    );
    mk_and(ge0, le_max, span)
}

fn mk_in_bounds(idx: TypedExpr, len: TypedExpr, inclusive: bool, span: Span) -> TypedExpr {
    let i64_ty = Type::Prim(PrimType::I64);
    let ge0 = mk_cmp(
        Builtin::Le,
        i64_ty.clone(),
        mk_int_lit(0, i64_ty.clone(), span),
        idx.clone(),
        span,
    );
    let upper = mk_cmp(
        if inclusive { Builtin::Le } else { Builtin::Lt },
        i64_ty,
        idx,
        len,
        span,
    );
    mk_and(ge0, upper, span)
}

fn mk_slice_bounds(lo: TypedExpr, hi: TypedExpr, len: TypedExpr, span: Span) -> TypedExpr {
    let i64_ty = Type::Prim(PrimType::I64);
    let ge0 = mk_cmp(
        Builtin::Le,
        i64_ty.clone(),
        mk_int_lit(0, i64_ty.clone(), span),
        lo.clone(),
        span,
    );
    let lo_le_hi = mk_cmp(Builtin::Le, i64_ty.clone(), lo, hi.clone(), span);
    let hi_le_len = mk_cmp(Builtin::Le, i64_ty, hi, len, span);
    mk_and(mk_and(ge0, lo_le_hi, span), hi_le_len, span)
}

fn mk_len_plus_const_le_i32_max(len: TypedExpr, delta: i128, span: Span) -> TypedExpr {
    let int_ty = Type::Prim(PrimType::SpecInt);
    let sum = mk_spec_add(
        mk_i64_to_int(len, span),
        mk_int_lit(delta, int_ty.clone(), span),
        span,
    );
    mk_cmp(
        Builtin::Le,
        int_ty.clone(),
        sum,
        mk_int_lit(I32_MAX, int_ty, span),
        span,
    )
}

fn mk_sum_le_i32_max(la: TypedExpr, lb: TypedExpr, span: Span) -> TypedExpr {
    let int_ty = Type::Prim(PrimType::SpecInt);
    let sum = mk_spec_add(mk_i64_to_int(la, span), mk_i64_to_int(lb, span), span);
    mk_cmp(
        Builtin::Le,
        int_ty.clone(),
        sum,
        mk_int_lit(I32_MAX, int_ty, span),
        span,
    )
}

fn mk_bytes_width_bounds(off: TypedExpr, len: TypedExpr, width: i128, span: Span) -> TypedExpr {
    let i64_ty = Type::Prim(PrimType::I64);
    let int_ty = Type::Prim(PrimType::SpecInt);
    let ge0 = mk_cmp(
        Builtin::Le,
        i64_ty.clone(),
        mk_int_lit(0, i64_ty, span),
        off.clone(),
        span,
    );
    let end_int = mk_spec_add(
        mk_i64_to_int(off, span),
        mk_int_lit(width, int_ty.clone(), span),
        span,
    );
    let le_len = mk_cmp(Builtin::Le, int_ty, end_int, mk_i64_to_int(len, span), span);
    mk_and(ge0, le_len, span)
}

fn mk_array_len(arr: TypedExpr, elem_ty: Option<Type>, span: Span) -> TypedExpr {
    let elem = elem_ty.unwrap_or_else(|| match &arr.ty {
        Type::Array(e) => (**e).clone(),
        _ => Type::Prim(PrimType::I64),
    });
    TypedExpr {
        kind: TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin: Builtin::ArrayLen,
                    type_args: vec![elem.clone()],
                },
                ty: Type::Func(
                    vec![Type::Array(Box::new(elem))],
                    Box::new(Type::Prim(PrimType::I64)),
                ),
                span,
            }),
            args: vec![arr],
        },
        ty: Type::Prim(PrimType::I64),
        span,
    }
}

fn mk_unary_len(builtin: Builtin, arg: TypedExpr, span: Span) -> TypedExpr {
    let arg_ty = arg.ty.clone();
    TypedExpr {
        kind: TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin,
                    type_args: vec![],
                },
                ty: Type::Func(vec![arg_ty], Box::new(Type::Prim(PrimType::I64))),
                span,
            }),
            args: vec![arg],
        },
        ty: Type::Prim(PrimType::I64),
        span,
    }
}

fn mk_utf8_boundary_guard(s: TypedExpr, idx: TypedExpr, len: TypedExpr, span: Span) -> TypedExpr {
    let i64_ty = Type::Prim(PrimType::I64);
    let i32_ty = Type::Prim(PrimType::I32);
    let lt_len = mk_cmp(Builtin::Lt, i64_ty.clone(), idx.clone(), len, span);
    let byte = TypedExpr {
        kind: TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin: Builtin::StrByteAt,
                    type_args: vec![],
                },
                ty: Type::Func(
                    vec![Type::Prim(PrimType::Str), i64_ty],
                    Box::new(i32_ty.clone()),
                ),
                span,
            }),
            args: vec![s, idx],
        },
        ty: i32_ty.clone(),
        span,
    };
    let masked = TypedExpr {
        kind: TypedExprKind::Call {
            callee: Box::new(TypedExpr {
                kind: TypedExprKind::BuiltinRef {
                    builtin: Builtin::BitAnd,
                    type_args: vec![i32_ty.clone()],
                },
                ty: Type::Func(
                    vec![i32_ty.clone(), i32_ty.clone()],
                    Box::new(i32_ty.clone()),
                ),
                span,
            }),
            args: vec![byte, mk_int_lit(192, i32_ty.clone(), span)],
        },
        ty: i32_ty.clone(),
        span,
    };
    let not_cont = mk_cmp(
        Builtin::Ne,
        i32_ty.clone(),
        masked,
        mk_int_lit(128, i32_ty, span),
        span,
    );
    TypedExpr {
        kind: TypedExprKind::Implies {
            lhs: Box::new(lt_len),
            rhs: Box::new(not_cont),
        },
        ty: Type::Prim(PrimType::Bool),
        span,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;
    use crate::typecheck::typecheck;

    fn collect(src: &str, fn_name: &str) -> Vec<SafetyObligation> {
        let prog = parse(src).expect("parse");
        let typed = typecheck(&prog).expect("typecheck");
        collect_safety_obligations(&typed, fn_name)
    }

    #[test]
    fn pure_total_builtins_emit_zero_safety_vcs() {
        let src = r#"
            (defn ^total total-ops [^i64 a ^i64 b ^f64 x ^f64 y ^(array i64) xs] -> i64
              (let [_ (+ a (- b (* a (abs b))))
                    _ (shl a 64)
                    _ (f64->i64 (/ x y))
                    _ (hash a)]
                (array-len xs)))
            (defn main [] nil)
        "#;
        assert!(collect(src, "total-ops").is_empty());
    }

    #[test]
    fn div_rem_if_path_condition_and_unreachable_vcs() {
        let src = r#"
            (defn safe-div [^i64 n ^i64 d] -> i64
              (if (= d 0) 0 (/ n d)))

            (defn rem-only [^i64 n ^i64 d] -> i64
              (% n d))

            (defn dead [] -> i64
              (unreachable))

            (defn main [] nil)
        "#;

        let div_vcs = collect(src, "safe-div");
        assert_eq!(div_vcs.len(), 2);
        assert_eq!(div_vcs[0].reason, SafetyReason::DivByZero);
        assert_eq!(div_vcs[1].reason, SafetyReason::DivMinOverflow);
        // Both VCs inside the `else` branch must be guarded by `Implies(not(= d 0), ...)`.
        assert!(matches!(
            div_vcs[0].guard.kind,
            TypedExprKind::Implies { .. }
        ));
        assert!(matches!(
            div_vcs[1].guard.kind,
            TypedExprKind::Implies { .. }
        ));

        let rem_vcs = collect(src, "rem-only");
        assert_eq!(rem_vcs.len(), 1);
        assert_eq!(rem_vcs[0].reason, SafetyReason::RemByZero);

        let dead_vcs = collect(src, "dead");
        assert_eq!(dead_vcs.len(), 1);
        assert_eq!(dead_vcs[0].reason, SafetyReason::ReachableUnreachable);
        assert!(matches!(
            dead_vcs[0].guard.kind,
            TypedExprKind::BoolLit(false)
        ));
    }

    #[test]
    fn str_bytes_array_and_char_emit_exact_safety_reasons() {
        let src = r#"
            (defn partial-ops [^i32 c ^str s ^bytes b ^(array i64) xs] -> i64
              (let [_ (i32->char c)
                    _ (str-slice s 0 1)
                    _ (bytes-get-i64-be b 0)
                    _ (bytes-to-str b)
                    _ (array-insert xs 0 42)]
                (array-get xs 0)))
            (defn main [] nil)
        "#;
        let reasons: Vec<SafetyReason> = collect(src, "partial-ops")
            .into_iter()
            .map(|o| o.reason)
            .collect();
        assert_eq!(
            reasons,
            vec![
                SafetyReason::InvalidUnicodeScalar,
                SafetyReason::StrBounds,
                SafetyReason::StrUtf8Boundary,
                SafetyReason::BytesBounds,
                SafetyReason::BytesInvalidUtf8,
                SafetyReason::ArrayBounds,
                SafetyReason::LengthOverflowI32Max,
                SafetyReason::ArrayBounds,
            ]
        );
    }
}
