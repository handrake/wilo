use std::collections::{HashMap, HashSet};

use crate::span::{CompileError, Span};
use crate::types::{FuncQuals, Qualifier, Type};

use super::{
    TypedDefn, TypedExpr, TypedExprKind, TypedLetRecBinding, TypedPattern, TypedPatternKind,
    TypedProgram,
};

pub(super) fn check_program(program: &TypedProgram) -> Result<(), CompileError> {
    let checker = UniquenessChecker { program };
    for name in &program.defn_order {
        let defn = &program.defns[name];
        checker.check_defn(defn)?;
    }
    Ok(())
}

struct UniquenessChecker<'a> {
    program: &'a TypedProgram,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct BindId(usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingKind {
    Shared,
    Uniq,
    Read,
}

#[derive(Debug, Clone)]
struct BindingState {
    name: String,
    kind: BindingKind,
    consumed_at: Option<Span>,
    func_quals: Option<FuncQuals>,
}

#[derive(Debug, Clone, Default)]
struct Env {
    names: HashMap<String, BindId>,
    states: Vec<BindingState>,
}

impl Env {
    fn insert(
        &mut self,
        name: String,
        kind: BindingKind,
        func_quals: Option<FuncQuals>,
    ) -> (BindId, Option<BindId>) {
        let id = BindId(self.states.len());
        self.states.push(BindingState {
            name: name.clone(),
            kind,
            consumed_at: None,
            func_quals,
        });
        let prev = self.names.insert(name, id);
        (id, prev)
    }

    fn lookup(&self, name: &str) -> Option<BindId> {
        self.names.get(name).copied()
    }

    fn state(&self, id: BindId) -> &BindingState {
        &self.states[id.0]
    }

    fn state_mut(&mut self, id: BindId) -> &mut BindingState {
        &mut self.states[id.0]
    }

    fn join_consumed_from(&mut self, branch: &Env, base_len: usize) {
        for i in 0..base_len {
            if self.states[i].consumed_at.is_none()
                && let Some(span) = branch.states[i].consumed_at
            {
                self.states[i].consumed_at = Some(span);
            }
        }
    }

    /// Build a fresh closure environment containing only `Shared` bindings from `self`.
    fn shared_only_env(&self) -> Env {
        let mut out = Env::default();
        for (name, &id) in &self.names {
            let st = self.state(id);
            if st.kind == BindingKind::Shared {
                out.insert(name.clone(), BindingKind::Shared, st.func_quals.clone());
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UseMode {
    Consume,
    Borrow,
}

#[derive(Debug, Clone)]
struct EvalResult {
    qual: Qualifier,
    func_quals: Option<FuncQuals>,
    borrowed_ids: Vec<BindId>,
}

impl EvalResult {
    fn shared() -> Self {
        Self {
            qual: Qualifier::Shared,
            func_quals: None,
            borrowed_ids: Vec::new(),
        }
    }

    fn with_qual(qual: Qualifier) -> Self {
        Self {
            qual,
            func_quals: None,
            borrowed_ids: Vec::new(),
        }
    }
}

fn defn_func_quals(defn: &TypedDefn) -> FuncQuals {
    FuncQuals {
        params: defn.param_quals.clone(),
        ret: defn.ret_qual,
    }
}

fn letrec_func_quals(b: &TypedLetRecBinding) -> FuncQuals {
    FuncQuals {
        params: b.param_quals.clone(),
        ret: b.ret_qual,
    }
}

fn binding_kind_from_qual(q: Qualifier) -> BindingKind {
    match q {
        Qualifier::Shared => BindingKind::Shared,
        Qualifier::Uniq => BindingKind::Uniq,
        Qualifier::Read => BindingKind::Read,
    }
}

fn check_func_quals_compat(
    actual: Option<&FuncQuals>,
    expected: Option<&FuncQuals>,
    span: Span,
    context: &str,
) -> Result<(), CompileError> {
    let Some(actual_fq) = actual else {
        return Ok(());
    };
    let default_expected;
    let exp_fq = match expected {
        Some(e) => e,
        None => {
            default_expected = FuncQuals::all_shared(actual_fq.params.len());
            &default_expected
        }
    };
    if !actual_fq.is_compatible_with(exp_fq) {
        return Err(CompileError::new(
            "uniqueness",
            format!("function qualifier mismatch in {context}"),
            span,
        ));
    }
    Ok(())
}

impl<'a> UniquenessChecker<'a> {
    fn check_defn(&self, defn: &TypedDefn) -> Result<(), CompileError> {
        let mut env = Env::default();
        for (((pname, _), &pqual), pfquals) in defn
            .params
            .iter()
            .zip(&defn.param_quals)
            .zip(&defn.param_func_quals)
        {
            env.insert(
                pname.clone(),
                binding_kind_from_qual(pqual),
                pfquals.clone(),
            );
        }
        let res = self.check_body(&defn.body, &mut env, UseMode::Consume)?;
        let ret_span = defn.body.last().map_or(defn.span, |e| e.span);
        self.check_return(
            &res,
            defn.ret_qual,
            defn.ret_func_quals.as_ref(),
            ret_span,
            &format!("`defn {}`", defn.name),
        )
    }

    fn check_return(
        &self,
        res: &EvalResult,
        expected_ret: Qualifier,
        expected_fquals: Option<&FuncQuals>,
        span: Span,
        owner: &str,
    ) -> Result<(), CompileError> {
        if res.qual == Qualifier::Read {
            return Err(CompileError::new(
                "uniqueness",
                format!("`(read ...)` borrow cannot escape via return from {owner}"),
                span,
            ));
        }
        if expected_ret == Qualifier::Uniq && res.qual != Qualifier::Uniq {
            return Err(CompileError::new(
                "uniqueness",
                format!(
                    "expected unique `(uniq ...)` return value from {owner}, found `{}`",
                    res.qual
                ),
                span,
            ));
        }
        check_func_quals_compat(
            res.func_quals.as_ref(),
            expected_fquals,
            span,
            &format!("return of {owner}"),
        )
    }

    fn check_body(
        &self,
        exprs: &[TypedExpr],
        env: &mut Env,
        mode: UseMode,
    ) -> Result<EvalResult, CompileError> {
        if exprs.is_empty() {
            return Ok(EvalResult::shared());
        }
        let last = exprs.len() - 1;
        for (i, expr) in exprs.iter().enumerate() {
            let m = if i == last { mode } else { UseMode::Consume };
            let res = self.check_expr(expr, env, m)?;
            if i == last {
                return Ok(res);
            }
        }
        Ok(EvalResult::shared())
    }

    fn check_expr(
        &self,
        expr: &TypedExpr,
        env: &mut Env,
        mode: UseMode,
    ) -> Result<EvalResult, CompileError> {
        match &expr.kind {
            TypedExprKind::IntLit(_)
            | TypedExprKind::FloatLit(_)
            | TypedExprKind::BoolLit(_)
            | TypedExprKind::CharLit(_)
            | TypedExprKind::StrLit(_)
            | TypedExprKind::NilLit => Ok(EvalResult::shared()),

            TypedExprKind::LocalVar(name) => {
                let Some(id) = env.lookup(name) else {
                    return Ok(EvalResult::shared());
                };
                let st = env.state(id).clone();
                match st.kind {
                    BindingKind::Shared => Ok(EvalResult {
                        qual: Qualifier::Shared,
                        func_quals: st.func_quals,
                        borrowed_ids: Vec::new(),
                    }),
                    BindingKind::Read => Ok(EvalResult {
                        qual: Qualifier::Read,
                        func_quals: None,
                        borrowed_ids: Vec::new(),
                    }),
                    BindingKind::Uniq => {
                        if let Some(_prev_span) = st.consumed_at {
                            return Err(CompileError::new(
                                "uniqueness",
                                format!("unique binding `{name}` was already consumed"),
                                expr.span,
                            ));
                        }
                        match mode {
                            UseMode::Consume => {
                                env.state_mut(id).consumed_at = Some(expr.span);
                                Ok(EvalResult::with_qual(Qualifier::Uniq))
                            }
                            UseMode::Borrow => Ok(EvalResult {
                                qual: Qualifier::Read,
                                func_quals: None,
                                borrowed_ids: vec![id],
                            }),
                        }
                    }
                }
            }

            TypedExprKind::DefnRef { name, .. } => {
                let fq = defn_func_quals(&self.program.defns[name]);
                Ok(EvalResult {
                    qual: Qualifier::Shared,
                    func_quals: Some(fq),
                    borrowed_ids: Vec::new(),
                })
            }

            TypedExprKind::BuiltinRef { builtin, .. } => Ok(EvalResult {
                qual: Qualifier::Shared,
                func_quals: Some(builtin.func_quals()),
                borrowed_ids: Vec::new(),
            }),

            TypedExprKind::RecordCtorRef { .. } | TypedExprKind::VariantCtorRef { .. } => {
                let arity = match &expr.ty {
                    Type::Func(ps, _) => ps.len(),
                    _ => 0,
                };
                Ok(EvalResult {
                    qual: Qualifier::Shared,
                    func_quals: Some(FuncQuals::all_shared(arity)),
                    borrowed_ids: Vec::new(),
                })
            }

            TypedExprKind::Tuple(elems) => {
                for e in elems {
                    let res = self.check_expr(e, env, UseMode::Consume)?;
                    if res.qual == Qualifier::Read {
                        return Err(CompileError::new(
                            "uniqueness",
                            "`(read ...)` borrow cannot be stored in a tuple",
                            e.span,
                        ));
                    }
                    check_func_quals_compat(
                        res.func_quals.as_ref(),
                        None,
                        e.span,
                        "tuple element",
                    )?;
                }
                Ok(EvalResult::shared())
            }

            TypedExprKind::Array(elems) => {
                for e in elems {
                    let res = self.check_expr(e, env, UseMode::Consume)?;
                    if res.qual == Qualifier::Read {
                        return Err(CompileError::new(
                            "uniqueness",
                            "`(read ...)` borrow cannot be stored in an array",
                            e.span,
                        ));
                    }
                    check_func_quals_compat(
                        res.func_quals.as_ref(),
                        None,
                        e.span,
                        "array element",
                    )?;
                }
                Ok(EvalResult::shared())
            }

            TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
                let res = self.check_expr(target, env, UseMode::Consume)?;
                if res.qual == Qualifier::Read {
                    return Err(CompileError::new(
                        "uniqueness",
                        "`(read ...)` borrow cannot be projected with `get`",
                        target.span,
                    ));
                }
                Ok(EvalResult::shared())
            }

            TypedExprKind::If {
                cond,
                then_br,
                else_br,
            } => {
                let cres = self.check_expr(cond, env, UseMode::Consume)?;
                if cres.qual == Qualifier::Read {
                    return Err(CompileError::new(
                        "uniqueness",
                        "`(read ...)` borrow cannot be used as `if` condition",
                        cond.span,
                    ));
                }
                let base_len = env.states.len();
                let mut then_env = env.clone();
                let mut else_env = env.clone();
                let tres = self.check_expr(then_br, &mut then_env, mode)?;
                let eres = self.check_expr(else_br, &mut else_env, mode)?;
                env.join_consumed_from(&then_env, base_len);
                env.join_consumed_from(&else_env, base_len);

                let qual = match (tres.qual, eres.qual) {
                    (Qualifier::Uniq, Qualifier::Uniq) => Qualifier::Uniq,
                    (Qualifier::Read, _) | (_, Qualifier::Read) => Qualifier::Read,
                    _ => Qualifier::Shared,
                };
                let func_quals = match (&tres.func_quals, &eres.func_quals) {
                    (Some(a), Some(b)) if a == b => Some(a.clone()),
                    (Some(a), None) => {
                        check_func_quals_compat(Some(a), None, then_br.span, "`if` branch")?;
                        None
                    }
                    (None, Some(b)) => {
                        check_func_quals_compat(Some(b), None, else_br.span, "`if` branch")?;
                        None
                    }
                    (Some(a), Some(b)) => {
                        check_func_quals_compat(Some(a), None, then_br.span, "`if` branch")?;
                        check_func_quals_compat(Some(b), None, else_br.span, "`if` branch")?;
                        None
                    }
                    (None, None) => None,
                };
                let mut borrowed_ids = tres.borrowed_ids;
                borrowed_ids.extend(eres.borrowed_ids);
                Ok(EvalResult {
                    qual,
                    func_quals,
                    borrowed_ids,
                })
            }

            TypedExprKind::Match { scrutinee, arms } => {
                let sres = self.check_expr(scrutinee, env, UseMode::Consume)?;
                let base_len = env.states.len();
                let mut arm_results = Vec::with_capacity(arms.len());
                let mut arm_envs = Vec::with_capacity(arms.len());
                for arm in arms {
                    let mut arm_env = env.clone();
                    bind_pattern(
                        &arm.pattern,
                        sres.qual,
                        sres.func_quals.as_ref(),
                        &mut arm_env,
                    );
                    let ares = self.check_body(&arm.body, &mut arm_env, mode)?;
                    arm_results.push((arm.span, ares));
                    arm_envs.push(arm_env);
                }
                for arm_env in &arm_envs {
                    env.join_consumed_from(arm_env, base_len);
                }
                let qual = if arm_results.is_empty() {
                    Qualifier::Shared
                } else if arm_results.iter().all(|(_, r)| r.qual == Qualifier::Uniq) {
                    Qualifier::Uniq
                } else if arm_results.iter().any(|(_, r)| r.qual == Qualifier::Read) {
                    Qualifier::Read
                } else {
                    Qualifier::Shared
                };
                let mut borrowed_ids = Vec::new();
                for (_, r) in &arm_results {
                    borrowed_ids.extend_from_slice(&r.borrowed_ids);
                }
                let func_quals = merge_arm_func_quals(&arm_results)?;
                Ok(EvalResult {
                    qual,
                    func_quals,
                    borrowed_ids,
                })
            }

            TypedExprKind::Let {
                bindings,
                binding_quals,
                body,
            } => {
                let mut saved_names: Vec<(String, Option<BindId>)> =
                    Vec::with_capacity(bindings.len());
                let mut local_ids: HashSet<BindId> = HashSet::with_capacity(bindings.len());
                for ((name, _, init), (ann_qual, ann_fquals)) in
                    bindings.iter().zip(binding_quals.iter())
                {
                    let res = self.check_expr(init, env, UseMode::Consume)?;
                    let (kind, fq) = match ann_qual {
                        Some(Qualifier::Uniq) => {
                            if res.qual != Qualifier::Uniq {
                                return Err(CompileError::new(
                                    "uniqueness",
                                    format!(
                                        "expected unique `(uniq ...)` value for binding `{name}`, found `{}`",
                                        res.qual
                                    ),
                                    init.span,
                                ));
                            }
                            (BindingKind::Uniq, None)
                        }
                        Some(Qualifier::Shared) => {
                            if res.qual == Qualifier::Read {
                                return Err(CompileError::new(
                                    "uniqueness",
                                    format!(
                                        "cannot coerce `(read ...)` borrow into owned binding `{name}`"
                                    ),
                                    init.span,
                                ));
                            }
                            check_func_quals_compat(
                                res.func_quals.as_ref(),
                                ann_fquals.as_ref(),
                                init.span,
                                &format!("`let` binding `{name}`"),
                            )?;
                            (BindingKind::Shared, ann_fquals.clone().or(res.func_quals))
                        }
                        Some(Qualifier::Read) => unreachable!("read disallowed on let bindings"),
                        None => (binding_kind_from_qual(res.qual), res.func_quals),
                    };
                    let (id, prev) = env.insert(name.clone(), kind, fq);
                    local_ids.insert(id);
                    saved_names.push((name.clone(), prev));
                }

                let mut body_res = self.check_body(body, env, mode)?;
                // Restore shadowed names (outer `BindId` consumption states stay preserved)
                for (name, prev) in saved_names.into_iter().rev() {
                    if let Some(prev_id) = prev {
                        env.names.insert(name, prev_id);
                    } else {
                        env.names.remove(&name);
                    }
                }
                // Filter out any borrowed ids belonging to now-popped locals
                body_res.borrowed_ids.retain(|id| !local_ids.contains(id));
                Ok(body_res)
            }

            TypedExprKind::LetRec { bindings, body } => {
                // 1. Reject capturing any outer `Uniq` or `Read` bindings in any `letrec` binding
                let mut sibling_names: HashSet<String> = HashSet::with_capacity(bindings.len());
                for b in bindings {
                    sibling_names.insert(b.name.clone());
                }
                for b in bindings {
                    let mut bound = sibling_names.clone();
                    for (pname, _) in &b.params {
                        bound.insert(pname.clone());
                    }
                    let mut free = Vec::new();
                    for e in &b.body {
                        collect_free_vars_with_spans(e, &bound, &mut free);
                    }
                    check_no_restricted_captures(&free, env, "`letrec` closure")?;
                }

                // 2. Check each `letrec` binding body in a shared-only env + siblings + own params
                let mut base_rec_env = env.shared_only_env();
                for b in bindings {
                    base_rec_env.insert(
                        b.name.clone(),
                        BindingKind::Shared,
                        Some(letrec_func_quals(b)),
                    );
                }
                for b in bindings {
                    let mut fn_env = base_rec_env.clone();
                    for (((pname, _), &pqual), pfquals) in
                        b.params.iter().zip(&b.param_quals).zip(&b.param_func_quals)
                    {
                        fn_env.insert(
                            pname.clone(),
                            binding_kind_from_qual(pqual),
                            pfquals.clone(),
                        );
                    }
                    let bres = self.check_body(&b.body, &mut fn_env, UseMode::Consume)?;
                    let ret_span = b.body.last().map_or(b.span, |e| e.span);
                    self.check_return(
                        &bres,
                        b.ret_qual,
                        b.ret_func_quals.as_ref(),
                        ret_span,
                        &format!("`letrec` binding `{}`", b.name),
                    )?;
                }

                // 3. Bind all `letrec` functions into `env` for the `letrec` body
                let mut saved_names = Vec::with_capacity(bindings.len());
                let mut local_ids = HashSet::with_capacity(bindings.len());
                for b in bindings {
                    let (id, prev) = env.insert(
                        b.name.clone(),
                        BindingKind::Shared,
                        Some(letrec_func_quals(b)),
                    );
                    local_ids.insert(id);
                    saved_names.push((b.name.clone(), prev));
                }
                let mut body_res = self.check_body(body, env, mode)?;
                for (name, prev) in saved_names.into_iter().rev() {
                    if let Some(prev_id) = prev {
                        env.names.insert(name, prev_id);
                    } else {
                        env.names.remove(&name);
                    }
                }
                body_res.borrowed_ids.retain(|id| !local_ids.contains(id));
                Ok(body_res)
            }

            TypedExprKind::Fn {
                params,
                param_quals,
                param_func_quals,
                ret_qual,
                ret_func_quals,
                body,
                ..
            } => {
                let mut bound: HashSet<String> = HashSet::with_capacity(params.len());
                for (pname, _) in params {
                    bound.insert(pname.clone());
                }
                let mut free = Vec::new();
                for e in body {
                    collect_free_vars_with_spans(e, &bound, &mut free);
                }
                check_no_restricted_captures(&free, env, "closure")?;

                let mut fn_env = env.shared_only_env();
                for (((pname, _), &pqual), pfquals) in params
                    .iter()
                    .zip(param_quals.iter())
                    .zip(param_func_quals.iter())
                {
                    fn_env.insert(
                        pname.clone(),
                        binding_kind_from_qual(pqual),
                        pfquals.clone(),
                    );
                }
                let bres = self.check_body(body, &mut fn_env, UseMode::Consume)?;
                let ret_span = body.last().map_or(expr.span, |e| e.span);
                self.check_return(&bres, *ret_qual, ret_func_quals.as_ref(), ret_span, "`fn`")?;

                Ok(EvalResult {
                    qual: Qualifier::Shared,
                    func_quals: Some(FuncQuals {
                        params: param_quals.clone(),
                        ret: *ret_qual,
                    }),
                    borrowed_ids: Vec::new(),
                })
            }

            TypedExprKind::Do(exprs) => self.check_body(exprs, env, mode),

            TypedExprKind::Qualify {
                expr: inner,
                qual,
                func_quals,
            } => {
                let res = self.check_expr(inner, env, UseMode::Consume)?;
                if res.qual == Qualifier::Read {
                    return Err(CompileError::new(
                        "uniqueness",
                        "`(read ...)` borrow cannot be coerced with `as`",
                        expr.span,
                    ));
                }
                if *qual == Qualifier::Uniq && res.qual != Qualifier::Uniq {
                    return Err(CompileError::new(
                        "uniqueness",
                        format!("cannot cast `{}` value to `(uniq ...)`", res.qual),
                        expr.span,
                    ));
                }
                check_func_quals_compat(
                    res.func_quals.as_ref(),
                    func_quals.as_ref(),
                    expr.span,
                    "`as`",
                )?;
                Ok(EvalResult {
                    qual: *qual,
                    func_quals: func_quals.clone().or(res.func_quals),
                    borrowed_ids: Vec::new(),
                })
            }

            TypedExprKind::Call { callee, args } => self.check_call(callee, args, env, expr.span),
        }
    }

    fn check_call(
        &self,
        callee: &TypedExpr,
        args: &[TypedExpr],
        env: &mut Env,
        call_span: Span,
    ) -> Result<EvalResult, CompileError> {
        let (fquals, param_fquals, ret_fquals) = match &callee.kind {
            TypedExprKind::DefnRef { name, .. } => {
                let defn = &self.program.defns[name];
                (
                    defn_func_quals(defn),
                    defn.param_func_quals.clone(),
                    defn.ret_func_quals.clone(),
                )
            }
            TypedExprKind::BuiltinRef { builtin, .. } => {
                (builtin.func_quals(), vec![None; args.len()], None)
            }
            TypedExprKind::RecordCtorRef { .. } | TypedExprKind::VariantCtorRef { .. } => (
                FuncQuals::all_shared(args.len()),
                vec![None; args.len()],
                None,
            ),
            _ => {
                let cres = self.check_expr(callee, env, UseMode::Consume)?;
                let fq = cres
                    .func_quals
                    .unwrap_or_else(|| FuncQuals::all_shared(args.len()));
                (fq, vec![None; args.len()], None)
            }
        };

        // Snapshot which bindings were already consumed BEFORE evaluating call arguments
        let pre_len = env.states.len();
        let pre_consumed: Vec<bool> = env.states.iter().map(|s| s.consumed_at.is_some()).collect();

        let mut call_borrows: Vec<(BindId, Span)> = Vec::new();
        for (idx, arg) in args.iter().enumerate() {
            let pqual = fquals.params.get(idx).copied().unwrap_or(Qualifier::Shared);
            let pfqual = param_fquals.get(idx).and_then(|o| o.as_ref());
            match pqual {
                Qualifier::Read => {
                    let ares = self.check_expr(arg, env, UseMode::Borrow)?;
                    for bid in ares.borrowed_ids {
                        call_borrows.push((bid, arg.span));
                    }
                }
                Qualifier::Uniq => {
                    let ares = self.check_expr(arg, env, UseMode::Consume)?;
                    if ares.qual != Qualifier::Uniq {
                        return Err(CompileError::new(
                            "uniqueness",
                            format!(
                                "argument {} requires `(uniq ...)` value, found `{}`",
                                idx + 1,
                                ares.qual
                            ),
                            arg.span,
                        ));
                    }
                }
                Qualifier::Shared => {
                    let ares = self.check_expr(arg, env, UseMode::Consume)?;
                    if ares.qual == Qualifier::Read {
                        return Err(CompileError::new(
                            "uniqueness",
                            format!(
                                "`(read ...)` borrow cannot be passed to non-`(read ...)` argument {}",
                                idx + 1
                            ),
                            arg.span,
                        ));
                    }
                    check_func_quals_compat(
                        ares.func_quals.as_ref(),
                        pfqual,
                        arg.span,
                        &format!("argument {}", idx + 1),
                    )?;
                }
            }
        }

        // Prevent simultaneous `(read ...)` borrow + consumption of the same unique binding
        // in one call (e.g. `(read-and-mutate u u)`).
        for (bid, borrow_span) in call_borrows {
            if bid.0 < pre_len && !pre_consumed[bid.0] && env.states[bid.0].consumed_at.is_some() {
                let name = &env.states[bid.0].name;
                return Err(CompileError::new(
                    "uniqueness",
                    format!(
                        "cannot both borrow `{name}` as `(read ...)` and consume `{name}` in the same call"
                    ),
                    borrow_span.merge(call_span),
                ));
            }
        }

        Ok(EvalResult {
            qual: fquals.ret,
            func_quals: ret_fquals,
            borrowed_ids: Vec::new(),
        })
    }
}

fn bind_pattern(
    pat: &TypedPattern,
    scrut_qual: Qualifier,
    scrut_fquals: Option<&FuncQuals>,
    env: &mut Env,
) {
    match &pat.kind {
        TypedPatternKind::Var(name) => {
            env.insert(
                name.clone(),
                binding_kind_from_qual(scrut_qual),
                scrut_fquals.cloned(),
            );
        }
        TypedPatternKind::Tuple(subs)
        | TypedPatternKind::Record { args: subs, .. }
        | TypedPatternKind::Variant { args: subs, .. } => {
            // Compound containers only hold `Shared` fields in Phase 1.
            for sp in subs {
                bind_pattern(sp, Qualifier::Shared, None, env);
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

fn merge_arm_func_quals(arms: &[(Span, EvalResult)]) -> Result<Option<FuncQuals>, CompileError> {
    let mut first: Option<&FuncQuals> = None;
    let mut all_same = true;
    for (_, res) in arms {
        match (&first, &res.func_quals) {
            (None, Some(fq)) => first = Some(fq),
            (Some(f), Some(fq)) if *f != fq => all_same = false,
            (Some(_), None) => all_same = false,
            _ => {}
        }
    }
    if all_same {
        return Ok(first.cloned());
    }
    for (span, res) in arms {
        check_func_quals_compat(res.func_quals.as_ref(), None, *span, "`match` arm")?;
    }
    Ok(None)
}

fn check_no_restricted_captures(
    free: &[(String, Span)],
    env: &Env,
    closure_label: &str,
) -> Result<(), CompileError> {
    for (name, span) in free {
        if let Some(id) = env.lookup(name) {
            match env.state(id).kind {
                BindingKind::Uniq => {
                    return Err(CompileError::new(
                        "uniqueness",
                        format!("cannot capture unique binding `{name}` in {closure_label}"),
                        *span,
                    ));
                }
                BindingKind::Read => {
                    return Err(CompileError::new(
                        "uniqueness",
                        format!(
                            "cannot capture `(read ...)` parameter `{name}` in {closure_label}"
                        ),
                        *span,
                    ));
                }
                BindingKind::Shared => {}
            }
        }
    }
    Ok(())
}

fn collect_free_vars_with_spans(
    expr: &TypedExpr,
    bound: &HashSet<String>,
    out: &mut Vec<(String, Span)>,
) {
    match &expr.kind {
        TypedExprKind::LocalVar(name) => {
            if !bound.contains(name) {
                out.push((name.clone(), expr.span));
            }
        }
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::StrLit(_)
        | TypedExprKind::NilLit
        | TypedExprKind::DefnRef { .. }
        | TypedExprKind::BuiltinRef { .. }
        | TypedExprKind::RecordCtorRef { .. }
        | TypedExprKind::VariantCtorRef { .. } => {}
        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) | TypedExprKind::Do(elems) => {
            for e in elems {
                collect_free_vars_with_spans(e, bound, out);
            }
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            collect_free_vars_with_spans(target, bound, out);
        }
        TypedExprKind::Qualify { expr: inner, .. } => {
            collect_free_vars_with_spans(inner, bound, out);
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_free_vars_with_spans(cond, bound, out);
            collect_free_vars_with_spans(then_br, bound, out);
            collect_free_vars_with_spans(else_br, bound, out);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_free_vars_with_spans(scrutinee, bound, out);
            for arm in arms {
                let mut arm_bound = bound.clone();
                collect_pattern_vars(&arm.pattern, &mut arm_bound);
                for e in &arm.body {
                    collect_free_vars_with_spans(e, &arm_bound, out);
                }
            }
        }
        TypedExprKind::Let { bindings, body, .. } => {
            let mut inner_bound = bound.clone();
            for (name, _, init) in bindings {
                collect_free_vars_with_spans(init, &inner_bound, out);
                inner_bound.insert(name.clone());
            }
            for e in body {
                collect_free_vars_with_spans(e, &inner_bound, out);
            }
        }
        TypedExprKind::LetRec { bindings, body } => {
            let mut inner_bound = bound.clone();
            for b in bindings {
                inner_bound.insert(b.name.clone());
            }
            for b in bindings {
                let mut fn_bound = inner_bound.clone();
                for (pname, _) in &b.params {
                    fn_bound.insert(pname.clone());
                }
                for e in &b.body {
                    collect_free_vars_with_spans(e, &fn_bound, out);
                }
            }
            for e in body {
                collect_free_vars_with_spans(e, &inner_bound, out);
            }
        }
        TypedExprKind::Fn { params, body, .. } => {
            let mut fn_bound = bound.clone();
            for (pname, _) in params {
                fn_bound.insert(pname.clone());
            }
            for e in body {
                collect_free_vars_with_spans(e, &fn_bound, out);
            }
        }
        TypedExprKind::Call { callee, args } => {
            collect_free_vars_with_spans(callee, bound, out);
            for a in args {
                collect_free_vars_with_spans(a, bound, out);
            }
        }
    }
}

fn collect_pattern_vars(pat: &TypedPattern, out: &mut HashSet<String>) {
    match &pat.kind {
        TypedPatternKind::Var(name) => {
            out.insert(name.clone());
        }
        TypedPatternKind::Tuple(subs)
        | TypedPatternKind::Record { args: subs, .. }
        | TypedPatternKind::Variant { args: subs, .. } => {
            for sp in subs {
                collect_pattern_vars(sp, out);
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
