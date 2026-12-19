use std::collections::HashMap;

use crate::scope::{ScopeMap, ScopeSet};
use crate::span::{CompileError, Span};
use crate::typecheck::{
    Builtin, TypedExpr, TypedExprKind, TypedLetRecBinding, TypedPattern, TypedPatternKind,
};
use crate::types::{ConcreteType, Type, TypeVarId, sanitize_wat_ident};

use super::{
    AdtId, ClosureCaptureField, ClosureEnvInfo, FuncBuildCtx, FuncId, LocalId, LoweredExpr,
    LoweredExprKind, Lowerer, RecordId, ScopeBinding, SigId, SubtypeId, WasmValType,
};

struct CaptureInfo {
    field_index: usize,
    ty: ConcreteType,
    nullable: bool,
}

struct InnerCapture {
    name: String,
    field: Option<CaptureInfo>,
}

fn insert_capture_bindings(
    inner_captures: Vec<InnerCapture>,
    env_local: LocalId,
    subtype_id: SubtypeId,
    inner_scope: &mut ScopeMap<String, ScopeBinding>,
) {
    for cap in inner_captures {
        match cap.field {
            None => {
                inner_scope.insert(cap.name, ScopeBinding::Unit);
            }
            Some(info) => {
                inner_scope.insert(
                    cap.name,
                    ScopeBinding::Capture {
                        index: info.field_index,
                        ty: info.ty,
                        env_local,
                        subtype_id,
                        nullable: info.nullable,
                    },
                );
            }
        }
    }
}

impl<'a> Lowerer<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_lambda(
        &mut self,
        params: &[(String, Type)],
        ret_ty: &Type,
        body: &[TypedExpr],
        span: Span,
        subst: &HashMap<TypeVarId, ConcreteType>,
        outer_scope: &ScopeMap<String, ScopeBinding>,
        wasm_ty: Option<WasmValType>,
    ) -> Result<LoweredExpr, CompileError> {
        let mut param_ctys = Vec::with_capacity(params.len());
        for (_, pty) in params {
            param_ctys.push(self.concretize(pty, subst, span)?);
        }
        let ret_cty = self.concretize(ret_ty, subst, span)?;
        let sig_id = self.intern_closure_sig(&param_ctys, &ret_cty)?;

        let mut bound: ScopeSet<&str> = params.iter().map(|(n, _)| n.as_str()).collect();
        let mut free_vars = Vec::new();
        for e in body {
            collect_free_locals(e, &mut bound, &mut free_vars);
        }

        let mut cap_exprs = Vec::new();
        let mut cap_wasm_fields = Vec::new();
        let mut inner_captures: Vec<InnerCapture> = Vec::new();

        for fv in free_vars {
            match &outer_scope[&fv] {
                ScopeBinding::Unit => {
                    inner_captures.push(InnerCapture {
                        name: fv,
                        field: None,
                    });
                }
                ScopeBinding::Local(lid, cty) | ScopeBinding::SelfEnv(lid, cty) => {
                    let wty = self.to_wasm_type(cty)?.unwrap();
                    let field_index = cap_wasm_fields.len();
                    cap_wasm_fields.push(ClosureCaptureField {
                        ty: wty,
                        mutable_nullable: false,
                    });
                    cap_exprs.push(LoweredExpr {
                        kind: LoweredExprKind::LocalGet(*lid),
                        wasm_ty: Some(wty),
                    });
                    inner_captures.push(InnerCapture {
                        name: fv,
                        field: Some(CaptureInfo {
                            field_index,
                            ty: cty.clone(),
                            nullable: false,
                        }),
                    });
                }
                ScopeBinding::Capture {
                    index,
                    ty,
                    env_local,
                    subtype_id,
                    nullable,
                } => {
                    let wty = self.to_wasm_type(ty)?.unwrap();
                    let field_index = cap_wasm_fields.len();
                    cap_wasm_fields.push(ClosureCaptureField {
                        ty: wty,
                        mutable_nullable: false,
                    });
                    cap_exprs.push(LoweredExpr {
                        kind: LoweredExprKind::LoadCapture {
                            env_local: *env_local,
                            subtype_id: *subtype_id,
                            field_index: *index + 1,
                            nullable: *nullable,
                        },
                        wasm_ty: Some(wty),
                    });
                    inner_captures.push(InnerCapture {
                        name: fv,
                        field: Some(CaptureInfo {
                            field_index,
                            ty: ty.clone(),
                            nullable: false,
                        }),
                    });
                }
            }
        }

        let subtype_id = self.alloc_subtype(sig_id, cap_wasm_fields);
        let lam_idx = self.lambda_counter;
        self.lambda_counter += 1;
        let func_id = self.alloc_func_slot(format!("lam_{lam_idx}"));
        self.declare_func(func_id);

        let mut inner_ctx = FuncBuildCtx::new();
        let env_local = inner_ctx.alloc_param();

        let mut inner_scope = ScopeMap::new();
        insert_capture_bindings(inner_captures, env_local, subtype_id, &mut inner_scope);

        let mut wasm_params = Vec::new();
        for ((pname, _), cty) in params.iter().zip(param_ctys) {
            if let Some(wty) = self.to_wasm_type(&cty)? {
                let lid = inner_ctx.alloc_param();
                wasm_params.push((lid, wty));
                inner_scope.insert(pname.clone(), ScopeBinding::Local(lid, cty));
            } else {
                inner_scope.insert(pname.clone(), ScopeBinding::Unit);
            }
        }

        let wasm_ret = self.to_wasm_type(&ret_cty)?;
        let mut lowered_body = Vec::with_capacity(body.len());
        for e in body {
            lowered_body.push(self.lower_expr(e, subst, &mut inner_scope, &mut inner_ctx)?);
        }

        let func = &mut self.funcs[func_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.locals = inner_ctx.locals;
        func.ret = wasm_ret;
        func.body = lowered_body;

        Ok(LoweredExpr {
            kind: LoweredExprKind::MakeClosure {
                subtype_id,
                func_id,
                captures: cap_exprs,
            },
            wasm_ty,
        })
    }

    pub(super) fn lower_letrec(
        &mut self,
        bindings: &[TypedLetRecBinding],
        body: &[TypedExpr],
        subst: &HashMap<TypeVarId, ConcreteType>,
        outer_scope: &mut ScopeMap<String, ScopeBinding>,
        ctx: &mut FuncBuildCtx,
        wasm_ty: Option<WasmValType>,
    ) -> Result<LoweredExpr, CompileError> {
        struct PendingRec {
            name: String,
            fn_cty: ConcreteType,
            param_ctys: Vec<ConcreteType>,
            ret_cty: ConcreteType,
            sig_id: SigId,
            local_id: LocalId,
            func_id: FuncId,
        }

        let mut pending = Vec::with_capacity(bindings.len());
        let mut letrec_map: HashMap<String, usize> = HashMap::new();

        // Pass 1: concretize signatures, allocate outer locals and lifted function slots
        for (idx, b) in bindings.iter().enumerate() {
            let fn_cty = self.concretize(&b.fn_ty, subst, b.span)?;
            let mut param_ctys = Vec::with_capacity(b.params.len());
            for (_, pty) in &b.params {
                param_ctys.push(self.concretize(pty, subst, b.span)?);
            }
            let ret_cty = self.concretize(&b.ret_ty, subst, b.span)?;
            let sig_id = self.intern_closure_sig(&param_ctys, &ret_cty)?;
            let local_id = ctx.alloc_local(WasmValType::ClosureRef(sig_id));
            let lam_idx = self.lambda_counter;
            self.lambda_counter += 1;
            let func_id = self.alloc_func_slot(format!("lam_{lam_idx}"));
            self.declare_func(func_id);

            letrec_map.insert(b.name.clone(), idx);
            pending.push(PendingRec {
                name: b.name.clone(),
                fn_cty,
                param_ctys,
                ret_cty,
                sig_id,
                local_id,
                func_id,
            });
        }

        // Pass 2: build each closure subtype, lift bodies, and collect backpatches
        let mut allocs = Vec::with_capacity(bindings.len());
        let mut backpatches = Vec::new();

        for (idx, b) in bindings.iter().enumerate() {
            let sig_id = pending[idx].sig_id;
            let local_id = pending[idx].local_id;
            let func_id = pending[idx].func_id;
            let fn_cty = pending[idx].fn_cty.clone();
            let param_ctys = pending[idx].param_ctys.clone();
            let ret_cty = pending[idx].ret_cty.clone();

            let mut bound: ScopeSet<&str> = b.params.iter().map(|(n, _)| n.as_str()).collect();
            let mut free_vars = Vec::new();
            for e in &b.body {
                collect_free_locals(e, &mut bound, &mut free_vars);
            }

            let mut cap_exprs = Vec::new();
            let mut cap_fields = Vec::new();
            let mut inner_captures: Vec<InnerCapture> = Vec::new();
            let bp_start = backpatches.len();

            for fv in free_vars {
                if fv == b.name {
                    // Self-reference uses `$env` directly (no capture field needed).
                    continue;
                }
                if let Some(&sib_idx) = letrec_map.get(&fv) {
                    let sib_sig = pending[sib_idx].sig_id;
                    let sib_cty = pending[sib_idx].fn_cty.clone();
                    let sib_local = pending[sib_idx].local_id;
                    let wty = WasmValType::ClosureRef(sib_sig);
                    let field_index = cap_fields.len();
                    cap_fields.push(ClosureCaptureField {
                        ty: wty,
                        mutable_nullable: true,
                    });
                    cap_exprs.push(LoweredExpr {
                        kind: LoweredExprKind::NullRef(wty),
                        wasm_ty: Some(wty),
                    });
                    inner_captures.push(InnerCapture {
                        name: fv,
                        field: Some(CaptureInfo {
                            field_index,
                            ty: sib_cty,
                            nullable: true,
                        }),
                    });
                    backpatches.push((local_id, SubtypeId(0), field_index, sib_local));
                } else {
                    match &outer_scope[&fv] {
                        ScopeBinding::Unit => {
                            inner_captures.push(InnerCapture {
                                name: fv,
                                field: None,
                            });
                        }
                        ScopeBinding::Local(lid, cty) | ScopeBinding::SelfEnv(lid, cty) => {
                            let wty = self.to_wasm_type(cty)?.unwrap();
                            let field_index = cap_fields.len();
                            cap_fields.push(ClosureCaptureField {
                                ty: wty,
                                mutable_nullable: false,
                            });
                            cap_exprs.push(LoweredExpr {
                                kind: LoweredExprKind::LocalGet(*lid),
                                wasm_ty: Some(wty),
                            });
                            inner_captures.push(InnerCapture {
                                name: fv,
                                field: Some(CaptureInfo {
                                    field_index,
                                    ty: cty.clone(),
                                    nullable: false,
                                }),
                            });
                        }
                        ScopeBinding::Capture {
                            index,
                            ty,
                            env_local,
                            subtype_id,
                            nullable,
                        } => {
                            let wty = self.to_wasm_type(ty)?.unwrap();
                            let field_index = cap_fields.len();
                            cap_fields.push(ClosureCaptureField {
                                ty: wty,
                                mutable_nullable: false,
                            });
                            cap_exprs.push(LoweredExpr {
                                kind: LoweredExprKind::LoadCapture {
                                    env_local: *env_local,
                                    subtype_id: *subtype_id,
                                    field_index: *index + 1,
                                    nullable: *nullable,
                                },
                                wasm_ty: Some(wty),
                            });
                            inner_captures.push(InnerCapture {
                                name: fv,
                                field: Some(CaptureInfo {
                                    field_index,
                                    ty: ty.clone(),
                                    nullable: false,
                                }),
                            });
                        }
                    }
                }
            }

            let subtype_id = self.alloc_subtype(sig_id, cap_fields);
            for bp in &mut backpatches[bp_start..] {
                bp.1 = subtype_id;
            }

            let mut inner_ctx = FuncBuildCtx::new();
            let env_local = inner_ctx.alloc_param();

            let mut inner_scope = ScopeMap::new();
            inner_scope.insert(b.name.clone(), ScopeBinding::SelfEnv(env_local, fn_cty));
            insert_capture_bindings(inner_captures, env_local, subtype_id, &mut inner_scope);

            let mut wasm_params = Vec::new();
            for ((pname, _), cty) in b.params.iter().zip(param_ctys) {
                if let Some(wty) = self.to_wasm_type(&cty)? {
                    let lid = inner_ctx.alloc_param();
                    wasm_params.push((lid, wty));
                    inner_scope.insert(pname.clone(), ScopeBinding::Local(lid, cty));
                } else {
                    inner_scope.insert(pname.clone(), ScopeBinding::Unit);
                }
            }

            let wasm_ret = self.to_wasm_type(&ret_cty)?;
            let mut lowered_body = Vec::with_capacity(b.body.len());
            for e in &b.body {
                lowered_body.push(self.lower_expr(e, subst, &mut inner_scope, &mut inner_ctx)?);
            }

            let func = &mut self.funcs[func_id.0];
            func.env = Some(ClosureEnvInfo {
                env_local,
                sig_id,
                subtype_id,
            });
            func.params = wasm_params;
            func.locals = inner_ctx.locals;
            func.ret = wasm_ret;
            func.body = lowered_body;

            allocs.push((local_id, subtype_id, func_id, cap_exprs));
        }

        // Pass 3: lower the `letrec` body with all bindings in scope
        let mut body_scope = outer_scope.enter();
        for p in pending {
            body_scope.insert(p.name, ScopeBinding::Local(p.local_id, p.fn_cty));
        }
        let mut lowered_body = Vec::with_capacity(body.len());
        for e in body {
            lowered_body.push(self.lower_expr(e, subst, &mut body_scope, ctx)?);
        }

        Ok(LoweredExpr {
            kind: LoweredExprKind::LetRec {
                allocs,
                backpatches,
                body: lowered_body,
            },
            wasm_ty,
        })
    }

    pub(super) fn get_or_make_defn_wrapper(
        &mut self,
        target_func: FuncId,
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> Result<(SubtypeId, FuncId), CompileError> {
        if let Some(&cached) = self.defn_wrapper_cache.get(&target_func) {
            return Ok(cached);
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty)?;
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let target_name = self.funcs[target_func.0].name.clone();
        let wrapper_id = self.alloc_func_slot(format!("wrap_{target_name}"));
        self.declare_func(wrapper_id);

        let mut ctx = FuncBuildCtx::new();
        let env_local = ctx.alloc_param();
        let mut wasm_params = Vec::new();
        let mut call_args = Vec::new();

        for pty in param_tys {
            if let Some(wty) = self.to_wasm_type(pty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                call_args.push(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(lid),
                    wasm_ty: Some(wty),
                });
            }
        }
        let wasm_ret = self.to_wasm_type(ret_ty)?;
        let body = vec![LoweredExpr {
            kind: LoweredExprKind::CallDirect {
                func_id: target_func,
                args: call_args,
            },
            wasm_ty: wasm_ret,
        }];

        let func = &mut self.funcs[wrapper_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.ret = wasm_ret;
        func.body = body;

        self.defn_wrapper_cache
            .insert(target_func, (subtype_id, wrapper_id));
        Ok((subtype_id, wrapper_id))
    }

    pub(super) fn get_or_make_builtin_wrapper(
        &mut self,
        builtin: Builtin,
        concrete_args: &[ConcreteType],
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> Result<(SubtypeId, FuncId), CompileError> {
        let key = (builtin, concrete_args.to_vec());
        if let Some(&cached) = self.builtin_wrapper_cache.get(&key) {
            return Ok(cached);
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty)?;
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let suffix: Vec<String> = concrete_args.iter().map(|t| t.mangle()).collect();
        let name = if suffix.is_empty() {
            format!("wrap_builtin_{}", sanitize_wat_ident(builtin.name()))
        } else {
            format!(
                "wrap_builtin_{}__{}",
                sanitize_wat_ident(builtin.name()),
                suffix.join("__")
            )
        };
        let wrapper_id = self.alloc_func_slot(name);
        self.declare_func(wrapper_id);

        let mut ctx = FuncBuildCtx::new();
        let env_local = ctx.alloc_param();
        let mut wasm_params = Vec::new();
        let mut op_args = Vec::new();
        for pty in param_tys {
            if let Some(wty) = self.to_wasm_type(pty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                op_args.push(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(lid),
                    wasm_ty: Some(wty),
                });
            } else {
                op_args.push(LoweredExpr {
                    kind: LoweredExprKind::Unit,
                    wasm_ty: None,
                });
            }
        }
        let wasm_ret = self.to_wasm_type(ret_ty)?;
        let body = vec![self.lower_builtin_call(builtin, concrete_args, op_args, wasm_ret)?];

        let func = &mut self.funcs[wrapper_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.ret = wasm_ret;
        func.body = body;

        self.builtin_wrapper_cache
            .insert(key, (subtype_id, wrapper_id));
        Ok((subtype_id, wrapper_id))
    }

    pub(super) fn get_or_make_record_ctor_wrapper(
        &mut self,
        record_id: RecordId,
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> Result<(SubtypeId, FuncId), CompileError> {
        if let Some(&cached) = self.record_ctor_wrapper_cache.get(&record_id) {
            return Ok(cached);
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty)?;
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let rec_name = self.records[record_id.0].name.clone();
        let wrapper_id = self.alloc_func_slot(format!("wrap_rec_{rec_name}_{}", record_id.0));
        self.declare_func(wrapper_id);

        let mut ctx = FuncBuildCtx::new();
        let env_local = ctx.alloc_param();
        let mut wasm_params = Vec::new();
        let mut ctor_args = Vec::new();
        for pty in param_tys {
            if let Some(wty) = self.to_wasm_type(pty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                ctor_args.push(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(lid),
                    wasm_ty: Some(wty),
                });
            }
        }
        let wasm_ret = self.to_wasm_type(ret_ty)?;
        let body = vec![LoweredExpr {
            kind: LoweredExprKind::MakeRecord {
                record_id,
                args: ctor_args,
            },
            wasm_ty: wasm_ret,
        }];

        let func = &mut self.funcs[wrapper_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.ret = wasm_ret;
        func.body = body;

        self.record_ctor_wrapper_cache
            .insert(record_id, (subtype_id, wrapper_id));
        Ok((subtype_id, wrapper_id))
    }

    pub(super) fn get_or_make_variant_ctor_wrapper(
        &mut self,
        adt_id: AdtId,
        variant_idx: usize,
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> Result<(SubtypeId, FuncId), CompileError> {
        let key = (adt_id, variant_idx);
        if let Some(&cached) = self.variant_ctor_wrapper_cache.get(&key) {
            return Ok(cached);
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty)?;
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let vname = self.adts[adt_id.0].variants[variant_idx].name.clone();
        let wrapper_id = self.alloc_func_slot(format!("wrap_var_{vname}_{}", adt_id.0));
        self.declare_func(wrapper_id);

        let mut ctx = FuncBuildCtx::new();
        let env_local = ctx.alloc_param();
        let mut wasm_params = Vec::new();
        let mut ctor_args = Vec::new();
        for pty in param_tys {
            if let Some(wty) = self.to_wasm_type(pty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                ctor_args.push(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(lid),
                    wasm_ty: Some(wty),
                });
            }
        }
        let wasm_ret = self.to_wasm_type(ret_ty)?;
        let body = vec![LoweredExpr {
            kind: LoweredExprKind::MakeVariant {
                adt_id,
                variant_idx,
                args: ctor_args,
            },
            wasm_ty: wasm_ret,
        }];

        let func = &mut self.funcs[wrapper_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.ret = wasm_ret;
        func.body = body;

        self.variant_ctor_wrapper_cache
            .insert(key, (subtype_id, wrapper_id));
        Ok((subtype_id, wrapper_id))
    }
}

fn collect_typed_pattern_binders<'a>(pat: &'a TypedPattern, bound: &mut ScopeSet<&'a str>) {
    match &pat.kind {
        TypedPatternKind::Var(name) => {
            bound.insert(name.as_str());
        }
        TypedPatternKind::Tuple(subs)
        | TypedPatternKind::Record { args: subs, .. }
        | TypedPatternKind::Variant { args: subs, .. } => {
            for p in subs {
                collect_typed_pattern_binders(p, bound);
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

pub(super) fn collect_free_locals<'a>(
    expr: &'a TypedExpr,
    bound: &mut ScopeSet<&'a str>,
    out: &mut Vec<String>,
) {
    match &expr.kind {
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
        TypedExprKind::LocalVar(name) => {
            if !bound.contains(name.as_str()) && !out.contains(name) {
                out.push(name.clone());
            }
        }
        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) => {
            for e in elems {
                collect_free_locals(e, bound, out);
            }
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            collect_free_locals(target, bound, out);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_free_locals(scrutinee, bound, out);
            for arm in arms {
                let mut arm_bound = bound.enter();
                collect_typed_pattern_binders(&arm.pattern, &mut arm_bound);
                for e in &arm.body {
                    collect_free_locals(e, &mut arm_bound, out);
                }
            }
        }
        TypedExprKind::Let { bindings, body } => {
            let mut inner_bound = bound.enter();
            for (bname, _, binit) in bindings {
                collect_free_locals(binit, &mut inner_bound, out);
                inner_bound.insert(bname.as_str());
            }
            for e in body {
                collect_free_locals(e, &mut inner_bound, out);
            }
        }
        TypedExprKind::LetRec { bindings, body } => {
            let mut inner_bound = bound.enter();
            for b in bindings {
                inner_bound.insert(b.name.as_str());
            }
            for b in bindings {
                let mut fn_bound = inner_bound.enter();
                for (pname, _) in &b.params {
                    fn_bound.insert(pname.as_str());
                }
                for e in &b.body {
                    collect_free_locals(e, &mut fn_bound, out);
                }
            }
            for e in body {
                collect_free_locals(e, &mut inner_bound, out);
            }
        }
        TypedExprKind::Fn { params, body, .. } => {
            let mut inner_bound = bound.enter();
            for (pname, _) in params {
                inner_bound.insert(pname.as_str());
            }
            for e in body {
                collect_free_locals(e, &mut inner_bound, out);
            }
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_free_locals(cond, bound, out);
            collect_free_locals(then_br, bound, out);
            collect_free_locals(else_br, bound, out);
        }
        TypedExprKind::Do(exprs) => {
            for e in exprs {
                collect_free_locals(e, bound, out);
            }
        }
        TypedExprKind::Call { callee, args } => {
            collect_free_locals(callee, bound, out);
            for a in args {
                collect_free_locals(a, bound, out);
            }
        }
        TypedExprKind::Implies { .. }
        | TypedExprKind::Iff { .. }
        | TypedExprKind::Forall { .. }
        | TypedExprKind::Exists { .. }
        | TypedExprKind::SpecRef { .. }
        | TypedExprKind::Ghost(_)
        | TypedExprKind::LetGhost { .. } => {
            unreachable!("spec/ghost expression must be erased before lowering")
        }
    }
}
