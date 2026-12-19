use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::ast::{EffectAnnotation, PrimType};
use crate::scope::ScopeMap;
use crate::span::{CompileError, Span};
use crate::typecheck::scc::tarjan_sccs;
use crate::typecheck::{Builtin, TypedExpr, TypedExprKind, TypedProgram};
use crate::types::{Constraint, Type, TypeVarId};

/// Three-level effect lattice: `PureTotal ⊑ PurePartial ⊑ Effectful`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Effect {
    /// Deterministic, no I/O, no mutable state, never traps, guaranteed to terminate.
    PureTotal = 0,
    /// Deterministic, no I/O, no mutable state, but may trap (e.g. div-by-zero, OOB)
    /// or diverge via unproved recursion.
    PurePartial = 1,
    /// Performs WASI I/O, reads nondeterministic clock, or mutates/observes `bytes-builder`.
    Effectful = 2,
}

impl Effect {
    pub fn join(self, other: Effect) -> Effect {
        self.max(other)
    }
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Effect::PureTotal => f.write_str("pure-total"),
            Effect::PurePartial => f.write_str("pure-partial"),
            Effect::Effectful => f.write_str("effectful"),
        }
    }
}

/// Summary of inferred effects and recursion status for every top-level `defn`.
#[derive(Debug, Clone, Default)]
pub struct EffectSummary {
    pub defn_effects: HashMap<String, Effect>,
    pub recursive_defns: HashSet<String>,
}

/// Exhaustive effect classification for every Wilo built-in (RFC-13 Section 2.1).
///
/// Intentionally avoids wildcard `_` arms so adding any future `Builtin` forces
/// an explicit effect classification at compile time.
pub fn builtin_effect(
    builtin: Builtin,
    operand_ty: Option<&Type>,
    var_constraints: &HashMap<TypeVarId, Constraint>,
) -> Effect {
    match builtin {
        // PureTotal: wrapping integer ops, masked shifts, IEEE-754 ops, saturating casts, total queries
        Builtin::Add
        | Builtin::Sub
        | Builtin::Mul
        | Builtin::Neg
        | Builtin::Eq
        | Builtin::Ne
        | Builtin::Lt
        | Builtin::Le
        | Builtin::Gt
        | Builtin::Ge
        | Builtin::Not
        | Builtin::Hash
        | Builtin::StrLen
        | Builtin::BytesEmpty
        | Builtin::BytesLen
        | Builtin::BytesFromStr
        | Builtin::BytesValidUtf8
        | Builtin::ArrayLen
        | Builtin::I32ToI64
        | Builtin::I32ToI64U
        | Builtin::I64ToI32
        | Builtin::I32ToF32
        | Builtin::I32ToF64
        | Builtin::I64ToF32
        | Builtin::I64ToF64
        | Builtin::F32ToF64
        | Builtin::F64ToF32
        | Builtin::F32ToI32
        | Builtin::F32ToI64
        | Builtin::F64ToI32
        | Builtin::F64ToI64
        | Builtin::CharToI32
        | Builtin::Sqrt
        | Builtin::Floor
        | Builtin::Ceil
        | Builtin::Trunc
        | Builtin::Nearest
        | Builtin::Abs
        | Builtin::Min
        | Builtin::Max
        | Builtin::BitAnd
        | Builtin::BitOr
        | Builtin::BitXor
        | Builtin::BitNot
        | Builtin::Shl
        | Builtin::ShrU
        | Builtin::ShrS
        | Builtin::Rotl
        | Builtin::Rotr
        | Builtin::Clz
        | Builtin::Ctz
        | Builtin::Popcnt
        | Builtin::I32ToInt
        | Builtin::I64ToInt => Effect::PureTotal,

        // Division: IEEE-754 float division is PureTotal; integer division may trap on 0 or MIN/-1.
        Builtin::Div => match operand_ty {
            Some(Type::Prim(PrimType::F32 | PrimType::F64)) => Effect::PureTotal,
            Some(Type::Var(id)) if var_constraints.get(id) == Some(&Constraint::FLOAT) => {
                Effect::PureTotal
            }
            _ => Effect::PurePartial,
        },

        // PurePartial: deterministic and referentially transparent, but may trap on invalid args
        Builtin::Rem
        | Builtin::I32ToChar
        | Builtin::Assert
        | Builtin::Unreachable
        | Builtin::StrByteAt
        | Builtin::StrConcat
        | Builtin::StrSlice
        | Builtin::BytesGet
        | Builtin::BytesGetI32Le
        | Builtin::BytesGetI32Be
        | Builtin::BytesGetI64Le
        | Builtin::BytesGetI64Be
        | Builtin::BytesSlice
        | Builtin::BytesConcat
        | Builtin::BytesToStr
        | Builtin::ArrayMake
        | Builtin::ArrayInit
        | Builtin::ArrayGet
        | Builtin::ArraySet
        | Builtin::ArraySlice
        | Builtin::ArrayConcat
        | Builtin::ArrayPush
        | Builtin::ArrayInsert
        | Builtin::ArrayRemove
        | Builtin::IntDiv
        | Builtin::IntMod => Effect::PurePartial,

        // Effectful: WASI stdout I/O, host clock, and stateful mutable bytes-builder
        Builtin::PrintChar
        | Builtin::PrintI64
        | Builtin::PrintStr
        | Builtin::Println
        | Builtin::ClockNs
        | Builtin::BytesBuilderNew
        | Builtin::BytesBuilderWithCapacity
        | Builtin::BytesBuilderZeroed
        | Builtin::BytesBuilderLen
        | Builtin::BytesBuilderGet
        | Builtin::BytesBuilderSet
        | Builtin::BytesBuilderSetI32Le
        | Builtin::BytesBuilderSetI32Be
        | Builtin::BytesBuilderSetI64Le
        | Builtin::BytesBuilderSetI64Be
        | Builtin::BytesBuilderPush
        | Builtin::BytesBuilderPushBytes
        | Builtin::BytesBuilderPushI32Le
        | Builtin::BytesBuilderPushI32Be
        | Builtin::BytesBuilderPushI64Le
        | Builtin::BytesBuilderPushI64Be
        | Builtin::BytesBuilderFreeze => Effect::Effectful,
    }
}

/// Runs SCC-ordered effect inference and validates all `^pure` / `^total` annotations.
pub fn check_effects(program: &TypedProgram) -> Result<EffectSummary, CompileError> {
    let mut deps: HashMap<String, Vec<String>> = HashMap::new();
    let mut all_order: Vec<String> =
        Vec::with_capacity(program.defn_order.len() + program.spec_order.len());
    for name in &program.defn_order {
        let defn = &program.defns[name];
        let mut refs = Vec::new();
        for expr in &defn.body {
            collect_defn_refs(expr, &mut refs);
        }
        deps.insert(name.clone(), refs);
        all_order.push(name.clone());
    }
    for name in &program.spec_order {
        let spec = &program.specs[name];
        let mut refs = Vec::new();
        for expr in &spec.body {
            collect_defn_refs(expr, &mut refs);
        }
        deps.insert(name.clone(), refs);
        all_order.push(name.clone());
    }

    let sccs = tarjan_sccs(&all_order, &deps);
    let mut defn_effects: HashMap<String, Effect> = HashMap::new();
    let mut recursive_defns: HashSet<String> = HashSet::new();

    for scc in sccs {
        let is_recursive = scc.len() > 1
            || (scc.len() == 1 && deps[&scc[0]].iter().any(|callee| callee == &scc[0]));
        let initial = if is_recursive {
            Effect::PurePartial
        } else {
            Effect::PureTotal
        };
        for name in &scc {
            defn_effects.insert(name.clone(), initial);
            if is_recursive {
                recursive_defns.insert(name.clone());
            }
        }

        // Lattice has height 2, so fixpoint converges in at most 3 iterations per SCC.
        for _ in 0..4 {
            let mut changed = false;
            for name in &scc {
                let (params, body) = if let Some(defn) = program.defns.get(name) {
                    (&defn.params, &defn.body)
                } else {
                    let spec = &program.specs[name];
                    (&spec.params, &spec.body)
                };
                let mut locals: ScopeMap<String, Option<Effect>> = ScopeMap::new();
                for (pname, _) in params {
                    locals.insert(pname.clone(), None);
                }
                let mut eff = initial;
                for expr in body {
                    let res =
                        infer_expr(expr, &defn_effects, &program.var_constraints, &mut locals);
                    eff = eff.join(res.effect);
                }
                if eff > defn_effects[name] {
                    defn_effects.insert(name.clone(), eff);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        // Validate annotations and purity on each defn/defspec in this SCC.
        for name in &scc {
            if let Some(defn) = program.defns.get(name) {
                let mut locals: ScopeMap<String, Option<Effect>> = ScopeMap::new();
                for (pname, _) in &defn.params {
                    locals.insert(pname.clone(), None);
                }
                let mut first_effectful: Option<(Span, String)> = None;
                for expr in &defn.body {
                    validate_letrec_annotations(
                        expr,
                        &defn_effects,
                        &program.var_constraints,
                        &mut locals,
                    )?;
                    let res =
                        infer_expr(expr, &defn_effects, &program.var_constraints, &mut locals);
                    if first_effectful.is_none() {
                        first_effectful = res.first_effectful;
                    }
                }

                if let Some(ann) = defn.effect {
                    if defn_effects[name] == Effect::Effectful {
                        let ann_str = match ann {
                            EffectAnnotation::Pure => "^pure",
                            EffectAnnotation::Total => "^total",
                        };
                        let (span, detail) = first_effectful.unwrap_or_else(|| {
                            (defn.span, "performs an effectful operation".to_string())
                        });
                        return Err(CompileError::new(
                            "effects",
                            format!("`{name}` is annotated `{ann_str}`, but {detail}"),
                            span,
                        ));
                    }
                }
            } else if let Some(spec) = program.specs.get(name) {
                let mut locals: ScopeMap<String, Option<Effect>> = ScopeMap::new();
                for (pname, _) in &spec.params {
                    locals.insert(pname.clone(), None);
                }
                let mut first_effectful: Option<(Span, String)> = None;
                for expr in &spec.body {
                    validate_letrec_annotations(
                        expr,
                        &defn_effects,
                        &program.var_constraints,
                        &mut locals,
                    )?;
                    let res =
                        infer_expr(expr, &defn_effects, &program.var_constraints, &mut locals);
                    if first_effectful.is_none() {
                        first_effectful = res.first_effectful;
                    }
                }
                if defn_effects[name] == Effect::Effectful {
                    let (span, detail) = first_effectful.unwrap_or_else(|| {
                        (spec.span, "performs an effectful operation".to_string())
                    });
                    return Err(CompileError::new(
                        "effects",
                        format!("`defspec {name}` must be pure, but {detail}"),
                        span,
                    ));
                }
            }
        }
    }

    // Validate contract purity after all SCCs have converged so contracts may
    // reference any `defn` or `defspec` regardless of SCC order.
    for name in &program.defn_order {
        let defn = &program.defns[name];
        let mut locals: ScopeMap<String, Option<Effect>> = ScopeMap::new();
        for (pname, _) in &defn.params {
            locals.insert(pname.clone(), None);
        }
        validate_contract_purity(
            &defn.contract,
            &format!("`defn {name}`"),
            &defn_effects,
            &program.var_constraints,
            &mut locals,
        )?;
    }

    // Validate record & ADT invariant purity after all SCCs have converged.
    for rec in program.records.values() {
        let mut locals: ScopeMap<String, Option<Effect>> = ScopeMap::new();
        for (fname, _) in &rec.fields {
            locals.insert(fname.clone(), None);
        }
        for inv in &rec.invariants {
            for e in &inv.exprs {
                let res = infer_expr(e, &defn_effects, &program.var_constraints, &mut locals);
                if res.effect == Effect::Effectful {
                    let (span, detail) = res
                        .first_effectful
                        .unwrap_or_else(|| (e.span, "performs an effectful operation".to_string()));
                    return Err(CompileError::new(
                        "effects",
                        format!(
                            "`invariant` on `defrecord {}` must be pure, but {detail}",
                            rec.name
                        ),
                        span,
                    ));
                }
            }
        }
    }
    for adt in program.adts.values() {
        for v in &adt.variants {
            if let Some(inv) = &v.invariant {
                let mut locals: ScopeMap<String, Option<Effect>> = ScopeMap::new();
                for b in &inv.binders {
                    locals.insert(b.clone(), None);
                }
                for e in &inv.exprs {
                    let res = infer_expr(e, &defn_effects, &program.var_constraints, &mut locals);
                    if res.effect == Effect::Effectful {
                        let (span, detail) = res.first_effectful.unwrap_or_else(|| {
                            (e.span, "performs an effectful operation".to_string())
                        });
                        return Err(CompileError::new(
                            "effects",
                            format!(
                                "`invariant` on variant `{}.{}` must be pure, but {detail}",
                                adt.name, v.name
                            ),
                            span,
                        ));
                    }
                }
            }
        }
        for inv in &adt.invariants {
            let mut locals: ScopeMap<String, Option<Effect>> = ScopeMap::new();
            for b in &inv.binders {
                locals.insert(b.clone(), None);
            }
            for e in &inv.exprs {
                let res = infer_expr(e, &defn_effects, &program.var_constraints, &mut locals);
                if res.effect == Effect::Effectful {
                    let (span, detail) = res
                        .first_effectful
                        .unwrap_or_else(|| (e.span, "performs an effectful operation".to_string()));
                    return Err(CompileError::new(
                        "effects",
                        format!(
                            "`invariant` on `deftype {}` must be pure, but {detail}",
                            adt.name
                        ),
                        span,
                    ));
                }
            }
        }
    }

    Ok(EffectSummary {
        defn_effects,
        recursive_defns,
    })
}

/// Validates that a specification expression contains no `Effect::Effectful` operations.
pub fn check_spec_expr_pure(
    expr: &TypedExpr,
    context_desc: &str,
    summary: &EffectSummary,
    var_constraints: &HashMap<TypeVarId, Constraint>,
) -> Result<(), CompileError> {
    let mut locals: ScopeMap<String, Option<Effect>> = ScopeMap::new();
    let res = infer_expr(expr, &summary.defn_effects, var_constraints, &mut locals);
    if res.effect == Effect::Effectful {
        let (span, detail) = res
            .first_effectful
            .unwrap_or_else(|| (expr.span, "performs an effectful operation".to_string()));
        return Err(CompileError::new(
            "effects",
            format!("{context_desc} must be pure, but {detail}"),
            span,
        ));
    }
    Ok(())
}

struct ExprEffect {
    effect: Effect,
    /// Latent effect if this expression evaluates to a known closure/function value.
    latent: Option<Effect>,
    first_effectful: Option<(Span, String)>,
}

impl ExprEffect {
    fn pure_total() -> Self {
        Self {
            effect: Effect::PureTotal,
            latent: None,
            first_effectful: None,
        }
    }

    fn merge(&mut self, other: ExprEffect) {
        self.effect = self.effect.join(other.effect);
        if self.first_effectful.is_none() {
            self.first_effectful = other.first_effectful;
        }
    }
}

fn infer_expr(
    expr: &TypedExpr,
    defn_effects: &HashMap<String, Effect>,
    var_constraints: &HashMap<TypeVarId, Constraint>,
    locals: &mut ScopeMap<String, Option<Effect>>,
) -> ExprEffect {
    match &expr.kind {
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::StrLit(_)
        | TypedExprKind::NilLit => ExprEffect::pure_total(),

        TypedExprKind::LocalVar(name) => ExprEffect {
            effect: Effect::PureTotal,
            latent: locals.get(name).copied().flatten(),
            first_effectful: None,
        },

        TypedExprKind::DefnRef { name, .. } | TypedExprKind::SpecRef { name, .. } => ExprEffect {
            effect: Effect::PureTotal,
            latent: defn_effects.get(name).copied(),
            first_effectful: None,
        },

        TypedExprKind::BuiltinRef { builtin, type_args } => {
            let eff = builtin_effect(*builtin, type_args.first(), var_constraints);
            ExprEffect {
                effect: Effect::PureTotal,
                latent: Some(eff),
                first_effectful: None,
            }
        }

        TypedExprKind::RecordCtorRef { .. } | TypedExprKind::VariantCtorRef { .. } => ExprEffect {
            effect: Effect::PureTotal,
            latent: Some(Effect::PureTotal),
            first_effectful: None,
        },

        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) => {
            let mut acc = ExprEffect::pure_total();
            for e in elems {
                acc.merge(infer_expr(e, defn_effects, var_constraints, locals));
            }
            acc
        }

        TypedExprKind::Do(exprs) => {
            let mut acc = ExprEffect::pure_total();
            let mut last_latent = None;
            for e in exprs {
                let r = infer_expr(e, defn_effects, var_constraints, locals);
                last_latent = r.latent;
                acc.merge(r);
            }
            acc.latent = last_latent;
            acc
        }

        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            let mut r = infer_expr(target, defn_effects, var_constraints, locals);
            // Projections from compound values do not preserve per-field closure latent effects.
            r.latent = None;
            r
        }

        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            let mut acc = infer_expr(cond, defn_effects, var_constraints, locals);
            let t = infer_expr(then_br, defn_effects, var_constraints, locals);
            let e = infer_expr(else_br, defn_effects, var_constraints, locals);
            let joined_latent = match (t.latent, e.latent) {
                (Some(a), Some(b)) => Some(a.join(b)),
                _ => None,
            };
            acc.merge(t);
            acc.merge(e);
            acc.latent = joined_latent;
            acc
        }

        TypedExprKind::Match { scrutinee, arms } => {
            let mut acc = infer_expr(scrutinee, defn_effects, var_constraints, locals);
            let mut arm_latent: Option<Effect> = None;
            let mut all_arms_known = !arms.is_empty();
            for arm in arms {
                let mut arm_locals = locals.enter();
                bind_pattern_locals(&arm.pattern, &mut arm_locals);
                let mut last_lat = None;
                for e in &arm.body {
                    let r = infer_expr(e, defn_effects, var_constraints, &mut arm_locals);
                    last_lat = r.latent;
                    acc.merge(r);
                }
                match (all_arms_known, arm_latent, last_lat) {
                    (true, None, Some(l)) => arm_latent = Some(l),
                    (true, Some(prev), Some(l)) => arm_latent = Some(prev.join(l)),
                    _ => {
                        all_arms_known = false;
                        arm_latent = None;
                    }
                }
            }
            acc.latent = arm_latent;
            acc
        }

        TypedExprKind::Let { bindings, body } => {
            let mut acc = ExprEffect::pure_total();
            let mut inner = locals.enter();
            for (name, _, val) in bindings {
                let r = infer_expr(val, defn_effects, var_constraints, &mut inner);
                let lat = r.latent;
                acc.merge(r);
                inner.insert(name.clone(), lat);
            }
            let mut last_latent = None;
            for e in body {
                let r = infer_expr(e, defn_effects, var_constraints, &mut inner);
                last_latent = r.latent;
                acc.merge(r);
            }
            acc.latent = last_latent;
            acc
        }

        TypedExprKind::LetRec { bindings, body } => {
            let mut inner = locals.enter();
            let inferred_bindings =
                infer_letrec_bindings(bindings, defn_effects, var_constraints, &mut inner);
            for le in inferred_bindings {
                inner.insert(le.name, Some(le.effect));
            }
            let mut acc = ExprEffect::pure_total();
            let mut last_latent = None;
            for e in body {
                let r = infer_expr(e, defn_effects, var_constraints, &mut inner);
                last_latent = r.latent;
                acc.merge(r);
            }
            acc.latent = last_latent;
            acc
        }

        TypedExprKind::Fn { params, body, .. } => {
            // Evaluating a lambda allocates a closure without executing its body (`PureTotal`),
            // while its body's effect becomes the closure's latent effect.
            let mut fn_locals = locals.enter();
            for (pname, _) in params {
                fn_locals.insert(pname.clone(), None);
            }
            let mut body_eff = Effect::PureTotal;
            for e in body {
                let r = infer_expr(e, defn_effects, var_constraints, &mut fn_locals);
                body_eff = body_eff.join(r.effect);
            }
            ExprEffect {
                effect: Effect::PureTotal,
                latent: Some(body_eff),
                first_effectful: None,
            }
        }

        TypedExprKind::Call { callee, args } => {
            let mut acc = infer_expr(callee, defn_effects, var_constraints, locals);
            let mut arg_latents = Vec::with_capacity(args.len());
            for arg in args {
                let r = infer_expr(arg, defn_effects, var_constraints, locals);
                arg_latents.push(r.latent);
                acc.merge(r);
            }

            match &callee.kind {
                TypedExprKind::BuiltinRef { builtin, type_args } => {
                    let b_eff = builtin_effect(*builtin, type_args.first(), var_constraints);
                    acc.effect = acc.effect.join(b_eff);
                    if b_eff == Effect::Effectful && acc.first_effectful.is_none() {
                        acc.first_effectful = Some((
                            expr.span,
                            format!("calls effectful built-in `{}`", builtin.name()),
                        ));
                    }
                    // `array-init` invokes its callback argument `args[1]`.
                    if *builtin == Builtin::ArrayInit {
                        let cb_eff = arg_latents
                            .get(1)
                            .copied()
                            .flatten()
                            .unwrap_or(Effect::Effectful);
                        acc.effect = acc.effect.join(cb_eff);
                        if cb_eff == Effect::Effectful && acc.first_effectful.is_none() {
                            acc.first_effectful = Some((
                                args.get(1).map_or(expr.span, |a| a.span),
                                "passes an effectful (or unknown) callback to `array-init`"
                                    .to_string(),
                            ));
                        }
                    }
                }
                TypedExprKind::DefnRef { name, .. } | TypedExprKind::SpecRef { name, .. } => {
                    let f_eff = defn_effects.get(name).copied().unwrap_or(Effect::Effectful);
                    acc.effect = acc.effect.join(f_eff);
                    if f_eff == Effect::Effectful && acc.first_effectful.is_none() {
                        acc.first_effectful =
                            Some((expr.span, format!("calls effectful function `{name}`")));
                    }
                }
                TypedExprKind::RecordCtorRef { .. } | TypedExprKind::VariantCtorRef { .. } => {}
                _ => {
                    let call_eff = acc.latent.unwrap_or(Effect::Effectful);
                    acc.effect = acc.effect.join(call_eff);
                    if call_eff == Effect::Effectful && acc.first_effectful.is_none() {
                        let detail = if let TypedExprKind::LocalVar(v) = &callee.kind {
                            if locals.get(v).copied().flatten().is_some() {
                                format!("calls effectful closure `{v}`")
                            } else {
                                format!(
                                    "invokes closure `{v}` with unknown (potentially effectful) effect"
                                )
                            }
                        } else {
                            "invokes a closure with effectful or unknown latent effect".to_string()
                        };
                        acc.first_effectful = Some((expr.span, detail));
                    }
                }
            }
            // Return values of calls do not track nested closure latent effects in Phase 1.
            acc.latent = None;
            acc
        }

        TypedExprKind::Implies { lhs, rhs } | TypedExprKind::Iff { lhs, rhs } => {
            let mut acc = infer_expr(lhs, defn_effects, var_constraints, locals);
            acc.merge(infer_expr(rhs, defn_effects, var_constraints, locals));
            acc.latent = None;
            acc
        }

        TypedExprKind::Forall { binders, body } | TypedExprKind::Exists { binders, body } => {
            let mut q_locals = locals.enter();
            for (bname, _) in binders {
                q_locals.insert(bname.clone(), None);
            }
            let mut acc = infer_expr(body, defn_effects, var_constraints, &mut q_locals);
            acc.latent = None;
            acc
        }

        TypedExprKind::Ghost(inner) => {
            let mut acc = infer_expr(inner, defn_effects, var_constraints, locals);
            acc.latent = None;
            acc
        }

        TypedExprKind::LetGhost { bindings, body } => {
            let mut acc = ExprEffect::pure_total();
            let mut inner = locals.enter();
            for (name, _, val) in bindings {
                let r = infer_expr(val, defn_effects, var_constraints, &mut inner);
                let lat = r.latent;
                acc.merge(r);
                inner.insert(name.clone(), lat);
            }
            let mut last_latent = None;
            for e in body {
                let r = infer_expr(e, defn_effects, var_constraints, &mut inner);
                last_latent = r.latent;
                acc.merge(r);
            }
            acc.latent = last_latent;
            acc
        }
    }
}

struct LetRecEffect {
    name: String,
    effect: Effect,
    first_effectful: Option<(Span, String)>,
}

fn infer_letrec_bindings(
    bindings: &[crate::typecheck::TypedLetRecBinding],
    defn_effects: &HashMap<String, Effect>,
    var_constraints: &HashMap<TypeVarId, Constraint>,
    inner: &mut ScopeMap<String, Option<Effect>>,
) -> Vec<LetRecEffect> {
    let mut effects: Vec<Effect> = vec![Effect::PurePartial; bindings.len()];
    let mut first_errs: Vec<Option<(Span, String)>> = vec![None; bindings.len()];

    for _ in 0..4 {
        for (b, &eff) in bindings.iter().zip(effects.iter()) {
            inner.insert(b.name.clone(), Some(eff));
        }
        let mut changed = false;
        for (idx, b) in bindings.iter().enumerate() {
            let mut fn_locals = inner.enter();
            for (pname, _) in &b.params {
                fn_locals.insert(pname.clone(), None);
            }
            let mut eff = Effect::PurePartial;
            let mut first_eff = None;
            for e in &b.body {
                let r = infer_expr(e, defn_effects, var_constraints, &mut fn_locals);
                eff = eff.join(r.effect);
                if first_eff.is_none() {
                    first_eff = r.first_effectful;
                }
            }
            if eff > effects[idx] {
                effects[idx] = eff;
                changed = true;
            }
            if first_errs[idx].is_none() {
                first_errs[idx] = first_eff;
            }
        }
        if !changed {
            break;
        }
    }

    bindings
        .iter()
        .zip(effects)
        .zip(first_errs)
        .map(|((b, effect), first_effectful)| LetRecEffect {
            name: b.name.clone(),
            effect,
            first_effectful,
        })
        .collect()
}

fn validate_letrec_annotations(
    expr: &TypedExpr,
    defn_effects: &HashMap<String, Effect>,
    var_constraints: &HashMap<TypeVarId, Constraint>,
    locals: &mut ScopeMap<String, Option<Effect>>,
) -> Result<(), CompileError> {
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
        | TypedExprKind::VariantCtorRef { .. } => Ok(()),

        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) | TypedExprKind::Do(elems) => {
            for e in elems {
                validate_letrec_annotations(e, defn_effects, var_constraints, locals)?;
            }
            Ok(())
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            validate_letrec_annotations(target, defn_effects, var_constraints, locals)
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            validate_letrec_annotations(cond, defn_effects, var_constraints, locals)?;
            validate_letrec_annotations(then_br, defn_effects, var_constraints, locals)?;
            validate_letrec_annotations(else_br, defn_effects, var_constraints, locals)
        }
        TypedExprKind::Match { scrutinee, arms } => {
            validate_letrec_annotations(scrutinee, defn_effects, var_constraints, locals)?;
            for arm in arms {
                let mut arm_locals = locals.enter();
                bind_pattern_locals(&arm.pattern, &mut arm_locals);
                for e in &arm.body {
                    validate_letrec_annotations(e, defn_effects, var_constraints, &mut arm_locals)?;
                }
            }
            Ok(())
        }
        TypedExprKind::Let { bindings, body } => {
            let mut inner = locals.enter();
            for (name, _, val) in bindings {
                validate_letrec_annotations(val, defn_effects, var_constraints, &mut inner)?;
                let lat = infer_expr(val, defn_effects, var_constraints, &mut inner).latent;
                inner.insert(name.clone(), lat);
            }
            for e in body {
                validate_letrec_annotations(e, defn_effects, var_constraints, &mut inner)?;
            }
            Ok(())
        }
        TypedExprKind::LetRec { bindings, body } => {
            let mut inner = locals.enter();
            let results =
                infer_letrec_bindings(bindings, defn_effects, var_constraints, &mut inner);
            for (b, le) in bindings.iter().zip(results.iter()) {
                inner.insert(b.name.clone(), Some(le.effect));
                if let Some(ann) = b.effect {
                    if le.effect == Effect::Effectful {
                        let ann_str = match ann {
                            EffectAnnotation::Pure => "^pure",
                            EffectAnnotation::Total => "^total",
                        };
                        let (span, detail) = le.first_effectful.clone().unwrap_or_else(|| {
                            (b.span, "performs an effectful operation".to_string())
                        });
                        return Err(CompileError::new(
                            "effects",
                            format!(
                                "`letrec` binding `{}` is annotated `{ann_str}`, but {detail}",
                                b.name
                            ),
                            span,
                        ));
                    }
                }
            }
            for b in bindings {
                let mut fn_locals = inner.enter();
                for (pname, _) in &b.params {
                    fn_locals.insert(pname.clone(), None);
                }
                validate_contract_purity(
                    &b.contract,
                    &format!("`letrec` binding `{}`", b.name),
                    defn_effects,
                    var_constraints,
                    &mut fn_locals,
                )?;
                for e in &b.body {
                    validate_letrec_annotations(e, defn_effects, var_constraints, &mut fn_locals)?;
                }
            }
            for e in body {
                validate_letrec_annotations(e, defn_effects, var_constraints, &mut inner)?;
            }
            Ok(())
        }
        TypedExprKind::Fn { params, body, .. } => {
            let mut fn_locals = locals.enter();
            for (pname, _) in params {
                fn_locals.insert(pname.clone(), None);
            }
            for e in body {
                validate_letrec_annotations(e, defn_effects, var_constraints, &mut fn_locals)?;
            }
            Ok(())
        }
        TypedExprKind::Call { callee, args } => {
            validate_letrec_annotations(callee, defn_effects, var_constraints, locals)?;
            for arg in args {
                validate_letrec_annotations(arg, defn_effects, var_constraints, locals)?;
            }
            Ok(())
        }
        TypedExprKind::Implies { lhs, rhs } | TypedExprKind::Iff { lhs, rhs } => {
            validate_letrec_annotations(lhs, defn_effects, var_constraints, locals)?;
            validate_letrec_annotations(rhs, defn_effects, var_constraints, locals)
        }
        TypedExprKind::Forall { binders, body } | TypedExprKind::Exists { binders, body } => {
            let mut q_locals = locals.enter();
            for (bname, _) in binders {
                q_locals.insert(bname.clone(), None);
            }
            validate_letrec_annotations(body, defn_effects, var_constraints, &mut q_locals)
        }
        TypedExprKind::Ghost(inner) => {
            let res = infer_expr(inner, defn_effects, var_constraints, locals);
            if res.effect == Effect::Effectful {
                let (span, detail) = res
                    .first_effectful
                    .unwrap_or_else(|| (inner.span, "performs an effectful operation".to_string()));
                return Err(CompileError::new(
                    "effects",
                    format!("`ghost` expression must be pure, but {detail}"),
                    span,
                ));
            }
            validate_letrec_annotations(inner, defn_effects, var_constraints, locals)
        }
        TypedExprKind::LetGhost { bindings, body } => {
            let mut inner = locals.enter();
            for (name, _, val) in bindings {
                let res = infer_expr(val, defn_effects, var_constraints, &mut inner);
                if res.effect == Effect::Effectful {
                    let (span, detail) = res.first_effectful.unwrap_or_else(|| {
                        (val.span, "performs an effectful operation".to_string())
                    });
                    return Err(CompileError::new(
                        "effects",
                        format!("`let-ghost` binding `{name}` must be pure, but {detail}"),
                        span,
                    ));
                }
                validate_letrec_annotations(val, defn_effects, var_constraints, &mut inner)?;
                inner.insert(name.clone(), res.latent);
            }
            for e in body {
                validate_letrec_annotations(e, defn_effects, var_constraints, &mut inner)?;
            }
            Ok(())
        }
    }
}

fn validate_contract_purity(
    contract: &crate::typecheck::TypedContract,
    owner: &str,
    defn_effects: &HashMap<String, Effect>,
    var_constraints: &HashMap<TypeVarId, Constraint>,
    locals: &mut ScopeMap<String, Option<Effect>>,
) -> Result<(), CompileError> {
    for req in &contract.requires {
        let res = infer_expr(req, defn_effects, var_constraints, locals);
        if res.effect == Effect::Effectful {
            let (span, detail) = res
                .first_effectful
                .unwrap_or_else(|| (req.span, "performs an effectful operation".to_string()));
            return Err(CompileError::new(
                "effects",
                format!("`requires` clause in {owner} must be pure, but {detail}"),
                span,
            ));
        }
    }
    for ens in &contract.ensures {
        let mut ens_locals = locals.enter();
        if let Some(rb) = &ens.ret_binder {
            ens_locals.insert(rb.clone(), None);
        }
        for e in &ens.exprs {
            let res = infer_expr(e, defn_effects, var_constraints, &mut ens_locals);
            if res.effect == Effect::Effectful {
                let (span, detail) = res
                    .first_effectful
                    .unwrap_or_else(|| (e.span, "performs an effectful operation".to_string()));
                return Err(CompileError::new(
                    "effects",
                    format!("`ensures` clause in {owner} must be pure, but {detail}"),
                    span,
                ));
            }
        }
    }
    Ok(())
}

fn bind_pattern_locals(
    pat: &crate::typecheck::TypedPattern,
    locals: &mut ScopeMap<String, Option<Effect>>,
) {
    use crate::typecheck::TypedPatternKind;
    match &pat.kind {
        TypedPatternKind::Var(name) => {
            locals.insert(name.clone(), None);
        }
        TypedPatternKind::Tuple(subs)
        | TypedPatternKind::Record { args: subs, .. }
        | TypedPatternKind::Variant { args: subs, .. } => {
            for p in subs {
                bind_pattern_locals(p, locals);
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

fn collect_defn_refs(expr: &TypedExpr, out: &mut Vec<String>) {
    match &expr.kind {
        TypedExprKind::DefnRef { name, .. } | TypedExprKind::SpecRef { name, .. } => {
            if !out.contains(name) {
                out.push(name.clone());
            }
        }
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::StrLit(_)
        | TypedExprKind::NilLit
        | TypedExprKind::LocalVar(_)
        | TypedExprKind::BuiltinRef { .. }
        | TypedExprKind::RecordCtorRef { .. }
        | TypedExprKind::VariantCtorRef { .. } => {}
        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) | TypedExprKind::Do(elems) => {
            for e in elems {
                collect_defn_refs(e, out);
            }
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            collect_defn_refs(target, out);
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_defn_refs(cond, out);
            collect_defn_refs(then_br, out);
            collect_defn_refs(else_br, out);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_defn_refs(scrutinee, out);
            for arm in arms {
                for e in &arm.body {
                    collect_defn_refs(e, out);
                }
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for (_, _, val) in bindings {
                collect_defn_refs(val, out);
            }
            for e in body {
                collect_defn_refs(e, out);
            }
        }
        TypedExprKind::LetRec { bindings, body } => {
            for b in bindings {
                for e in &b.body {
                    collect_defn_refs(e, out);
                }
            }
            for e in body {
                collect_defn_refs(e, out);
            }
        }
        TypedExprKind::Fn { body, .. } => {
            for e in body {
                collect_defn_refs(e, out);
            }
        }
        TypedExprKind::Call { callee, args } => {
            collect_defn_refs(callee, out);
            for a in args {
                collect_defn_refs(a, out);
            }
        }
        TypedExprKind::Implies { lhs, rhs } | TypedExprKind::Iff { lhs, rhs } => {
            collect_defn_refs(lhs, out);
            collect_defn_refs(rhs, out);
        }
        TypedExprKind::Forall { body, .. }
        | TypedExprKind::Exists { body, .. }
        | TypedExprKind::Ghost(body) => {
            collect_defn_refs(body, out);
        }
        TypedExprKind::LetGhost { bindings, body } => {
            for (_, _, val) in bindings {
                collect_defn_refs(val, out);
            }
            for e in body {
                collect_defn_refs(e, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn div_effect_distinguishes_float_from_int() {
        let empty = HashMap::new();
        assert_eq!(
            builtin_effect(Builtin::Div, Some(&Type::Prim(PrimType::F32)), &empty),
            Effect::PureTotal
        );
        assert_eq!(
            builtin_effect(Builtin::Div, Some(&Type::Prim(PrimType::F64)), &empty),
            Effect::PureTotal
        );
        assert_eq!(
            builtin_effect(Builtin::Div, Some(&Type::Prim(PrimType::I32)), &empty),
            Effect::PurePartial
        );
        assert_eq!(
            builtin_effect(Builtin::Div, Some(&Type::Prim(PrimType::I64)), &empty),
            Effect::PurePartial
        );

        let mut float_var = HashMap::new();
        float_var.insert(TypeVarId(0), Constraint::FLOAT);
        assert_eq!(
            builtin_effect(Builtin::Div, Some(&Type::Var(TypeVarId(0))), &float_var),
            Effect::PureTotal
        );
    }

    #[test]
    fn io_and_builder_builtins_are_effectful() {
        let empty = HashMap::new();
        for b in [
            Builtin::PrintChar,
            Builtin::PrintI64,
            Builtin::PrintStr,
            Builtin::Println,
            Builtin::ClockNs,
            Builtin::BytesBuilderNew,
            Builtin::BytesBuilderWithCapacity,
            Builtin::BytesBuilderZeroed,
            Builtin::BytesBuilderLen,
            Builtin::BytesBuilderGet,
            Builtin::BytesBuilderSet,
            Builtin::BytesBuilderPush,
            Builtin::BytesBuilderFreeze,
        ] {
            assert_eq!(builtin_effect(b, None, &empty), Effect::Effectful);
        }
    }
}
