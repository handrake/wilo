use std::collections::HashMap;

use crate::scope::ScopeMap;
use crate::span::{CompileError, Span};
use crate::typecheck::{
    Builtin, TypedDefn, TypedExpr, TypedExprKind, TypedPattern, TypedPatternKind,
};
use crate::types::{ConcreteType, TypeVarId, sanitize_wat_ident};

use super::{
    ArrayHelper, ArrayTarget, FuncBuildCtx, FuncId, LoweredExpr, LoweredExprKind, LoweredMatchArm,
    LoweredPattern, LoweredSubPattern, Lowerer, ScopeBinding, WasmValType,
};

impl<'a> Lowerer<'a> {
    pub(super) fn monomorphize_defn(
        &mut self,
        name: &str,
        type_args: &[ConcreteType],
        call_span: Span,
    ) -> Result<FuncId, CompileError> {
        let key = (name.to_string(), type_args.to_vec());
        if let Some(&id) = self.mono_cache.get(&key) {
            return Ok(id);
        }

        let defn: &TypedDefn = &self.program.defns[name];
        if defn.scheme.quantified.len() != type_args.len() {
            return Err(CompileError::new(
                "lower",
                format!(
                    "internal error: wrong number of type arguments for `{name}` (expected {}, got {})",
                    defn.scheme.quantified.len(),
                    type_args.len()
                ),
                call_span,
            ));
        }

        let mut subst = HashMap::new();
        for ((var_id, _), ct) in defn.scheme.quantified.iter().zip(type_args.iter()) {
            subst.insert(*var_id, ct.clone());
        }

        let mangled = if type_args.is_empty() {
            sanitize_wat_ident(name)
        } else {
            let suffix: Vec<String> = type_args.iter().map(|t| t.mangle()).collect();
            format!("{}__{}", sanitize_wat_ident(name), suffix.join("__"))
        };

        let func_id = self.alloc_func_slot(mangled);
        self.mono_cache.insert(key, func_id);

        let mut ctx = FuncBuildCtx::new();
        let mut scope = ScopeMap::new();
        let mut wasm_params = Vec::new();

        for (pname, pty) in &defn.params {
            let cty = self.concretize(pty, &subst, defn.span)?;
            if let Some(wty) = self.to_wasm_type(&cty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                scope.insert(pname.clone(), ScopeBinding::Local(lid, cty));
            } else {
                scope.insert(pname.clone(), ScopeBinding::Unit);
            }
        }

        let ret_cty = self.concretize(&defn.ret_ty, &subst, defn.span)?;
        let wasm_ret = self.to_wasm_type(&ret_cty)?;

        let mut lowered_body = Vec::with_capacity(defn.body.len());
        for expr in &defn.body {
            lowered_body.push(self.lower_expr(expr, &subst, &mut scope, &mut ctx)?);
        }

        let func = &mut self.funcs[func_id.0];
        func.params = wasm_params;
        func.locals = ctx.locals;
        func.ret = wasm_ret;
        func.body = lowered_body;

        Ok(func_id)
    }

    pub(super) fn lower_expr(
        &mut self,
        expr: &TypedExpr,
        subst: &HashMap<TypeVarId, ConcreteType>,
        scope: &mut ScopeMap<String, ScopeBinding>,
        ctx: &mut FuncBuildCtx,
    ) -> Result<LoweredExpr, CompileError> {
        let cty = self.concretize(&expr.ty, subst, expr.span)?;
        let wasm_ty = self.to_wasm_type(&cty)?;

        match &expr.kind {
            TypedExprKind::IntLit(v) => match cty {
                ConcreteType::I32 => {
                    let val = i32::try_from(*v).map_err(|_| {
                        CompileError::new(
                            "lower",
                            format!("integer literal `{v}` out of range for `i32`"),
                            expr.span,
                        )
                    })?;
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::I32Const(val),
                        wasm_ty,
                    })
                }
                ConcreteType::I64 => {
                    let val = i64::try_from(*v).map_err(|_| {
                        CompileError::new(
                            "lower",
                            format!("integer literal `{v}` out of range for `i64`"),
                            expr.span,
                        )
                    })?;
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::I64Const(val),
                        wasm_ty,
                    })
                }
                _ => Err(CompileError::new(
                    "lower",
                    format!("internal error: integer literal with non-integer type `{cty}`"),
                    expr.span,
                )),
            },
            TypedExprKind::FloatLit(v) => match cty {
                ConcreteType::F32 => {
                    let val = *v as f32;
                    if !val.is_finite() {
                        return Err(CompileError::new(
                            "lower",
                            format!("float literal `{v:?}` out of range for `f32`"),
                            expr.span,
                        ));
                    }
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::F32Const(val),
                        wasm_ty,
                    })
                }
                ConcreteType::F64 => Ok(LoweredExpr {
                    kind: LoweredExprKind::F64Const(*v),
                    wasm_ty,
                }),
                _ => Err(CompileError::new(
                    "lower",
                    format!("internal error: float literal with non-float type `{cty}`"),
                    expr.span,
                )),
            },
            TypedExprKind::BoolLit(b) => Ok(LoweredExpr {
                kind: LoweredExprKind::I32Const(if *b { 1 } else { 0 }),
                wasm_ty,
            }),
            TypedExprKind::CharLit(c) => Ok(LoweredExpr {
                kind: LoweredExprKind::I32Const(*c as u32 as i32),
                wasm_ty,
            }),
            TypedExprKind::StrLit(s) => {
                let id = self.intern_str_lit(s);
                Ok(LoweredExpr {
                    kind: LoweredExprKind::StrLit(id),
                    wasm_ty,
                })
            }
            TypedExprKind::NilLit => Ok(LoweredExpr {
                kind: LoweredExprKind::Unit,
                wasm_ty: None,
            }),
            TypedExprKind::LocalVar(name) => match &scope[name] {
                ScopeBinding::Unit => Ok(LoweredExpr {
                    kind: LoweredExprKind::Unit,
                    wasm_ty: None,
                }),
                ScopeBinding::Local(lid, _) | ScopeBinding::SelfEnv(lid, _) => Ok(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(*lid),
                    wasm_ty,
                }),
                ScopeBinding::Capture {
                    index,
                    env_local,
                    subtype_id,
                    nullable,
                    ..
                } => Ok(LoweredExpr {
                    kind: LoweredExprKind::LoadCapture {
                        env_local: *env_local,
                        subtype_id: *subtype_id,
                        field_index: *index + 1,
                        nullable: *nullable,
                    },
                    wasm_ty,
                }),
            },
            TypedExprKind::DefnRef { name, type_args } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let target_func = self.monomorphize_defn(name, &concrete_args, expr.span)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("defn ref must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_defn_wrapper(target_func, param_tys, ret_ty)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeClosure {
                        subtype_id,
                        func_id: wrapper_func,
                        captures: vec![],
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::BuiltinRef { builtin, type_args } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("builtin ref must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_builtin_wrapper(*builtin, &concrete_args, param_tys, ret_ty)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeClosure {
                        subtype_id,
                        func_id: wrapper_func,
                        captures: vec![],
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::RecordCtorRef {
                record_name,
                type_args,
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let record_id = self.intern_record(record_name, &concrete_args)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("record ctor must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_record_ctor_wrapper(record_id, param_tys, ret_ty)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeClosure {
                        subtype_id,
                        func_id: wrapper_func,
                        captures: vec![],
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::VariantCtorRef {
                adt_name,
                variant_idx,
                type_args,
                ..
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let adt_id = self.intern_adt(adt_name, &concrete_args)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("variant ctor must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_variant_ctor_wrapper(adt_id, *variant_idx, param_tys, ret_ty)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeClosure {
                        subtype_id,
                        func_id: wrapper_func,
                        captures: vec![],
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Tuple(elems) => {
                let Some(WasmValType::TupleRef(tuple_id)) = wasm_ty else {
                    unreachable!("tuple must have TupleRef wasm type");
                };
                let mut largs = Vec::with_capacity(elems.len());
                for e in elems {
                    largs.push(self.lower_expr(e, subst, scope, ctx)?);
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeTuple {
                        tuple_id,
                        args: largs,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Array(elems) => {
                let target = match wasm_ty {
                    Some(WasmValType::ArrayRef(aid)) => ArrayTarget::Typed(aid),
                    Some(WasmValType::UnitArrayRef) => ArrayTarget::Unit,
                    _ => unreachable!("array expression must have ArrayRef or UnitArrayRef type"),
                };
                let mut largs = Vec::with_capacity(elems.len());
                for e in elems {
                    largs.push(self.lower_expr(e, subst, scope, ctx)?);
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeArray {
                        target,
                        args: largs,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::TupleGet { target, index } => {
                let ltarget = self.lower_expr(target, subst, scope, ctx)?;
                let Some(WasmValType::TupleRef(tuple_id)) = ltarget.wasm_ty else {
                    unreachable!("TupleGet target must be TupleRef");
                };
                let wasm_field_idx = self.tuples[tuple_id.0].field_map[*index];
                Ok(LoweredExpr {
                    kind: LoweredExprKind::TupleGet {
                        target: Box::new(ltarget),
                        tuple_id,
                        wasm_field_idx,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::RecordGet {
                target,
                record_name,
                type_args,
                field_index,
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let record_id = self.intern_record(record_name, &concrete_args)?;
                let ltarget = self.lower_expr(target, subst, scope, ctx)?;
                let wasm_field_idx = self.records[record_id.0].field_map[*field_index];
                Ok(LoweredExpr {
                    kind: LoweredExprKind::RecordGet {
                        target: Box::new(ltarget),
                        record_id,
                        wasm_field_idx,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Match { scrutinee, arms } => {
                let lscrut = self.lower_expr(scrutinee, subst, scope, ctx)?;
                let scrutinee_local = lscrut.wasm_ty.map(|w| ctx.alloc_local(w));
                let mut lowered_arms = Vec::with_capacity(arms.len());
                for arm in arms {
                    let mut arm_scope = scope.enter();
                    let lpat = self.lower_pattern(&arm.pattern, subst, &mut arm_scope, ctx)?;
                    let mut lbody = Vec::with_capacity(arm.body.len());
                    for e in &arm.body {
                        lbody.push(self.lower_expr(e, subst, &mut arm_scope, ctx)?);
                    }
                    lowered_arms.push(LoweredMatchArm {
                        pattern: lpat,
                        body: lbody,
                    });
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::Match {
                        scrutinee: Box::new(lscrut),
                        scrutinee_local,
                        arms: lowered_arms,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Let { bindings, body, .. } => {
                let mut inner_scope = scope.enter();
                let mut lowered_bindings = Vec::with_capacity(bindings.len());
                for (bname, bty, binit) in bindings {
                    let bcty = self.concretize(bty, subst, binit.span)?;
                    let lowered_init = self.lower_expr(binit, subst, &mut inner_scope, ctx)?;
                    if let Some(bwty) = self.to_wasm_type(&bcty)? {
                        let lid = ctx.alloc_local(bwty);
                        inner_scope.insert(bname.clone(), ScopeBinding::Local(lid, bcty));
                        lowered_bindings.push((Some(lid), lowered_init));
                    } else {
                        inner_scope.insert(bname.clone(), ScopeBinding::Unit);
                        lowered_bindings.push((None, lowered_init));
                    }
                }
                let mut lowered_body = Vec::with_capacity(body.len());
                for e in body {
                    lowered_body.push(self.lower_expr(e, subst, &mut inner_scope, ctx)?);
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::Let {
                        bindings: lowered_bindings,
                        body: lowered_body,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::LetRec { bindings, body } => {
                self.lower_letrec(bindings, body, subst, scope, ctx, wasm_ty)
            }
            TypedExprKind::Fn {
                params,
                ret_ty,
                body,
                ..
            } => self.lower_lambda(params, ret_ty, body, expr.span, subst, scope, wasm_ty),
            TypedExprKind::If {
                cond,
                then_br,
                else_br,
            } => {
                let lcond = self.lower_expr(cond, subst, scope, ctx)?;
                let lthen = self.lower_expr(then_br, subst, scope, ctx)?;
                let lelse = self.lower_expr(else_br, subst, scope, ctx)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::If {
                        cond: Box::new(lcond),
                        then_br: Box::new(lthen),
                        else_br: Box::new(lelse),
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Do(exprs) => {
                let mut lowered = Vec::with_capacity(exprs.len());
                for e in exprs {
                    lowered.push(self.lower_expr(e, subst, scope, ctx)?);
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::Do(lowered),
                    wasm_ty,
                })
            }
            TypedExprKind::Qualify { expr: inner, .. } => self.lower_expr(inner, subst, scope, ctx),
            TypedExprKind::Call { callee, args } => match &callee.kind {
                TypedExprKind::DefnRef { name, type_args } => {
                    let concrete_args = self.concretize_vec(type_args, subst, callee.span)?;
                    let func_id = self.monomorphize_defn(name, &concrete_args, callee.span)?;
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::CallDirect {
                            func_id,
                            args: largs,
                        },
                        wasm_ty,
                    })
                }
                TypedExprKind::BuiltinRef { builtin, type_args } => {
                    let concrete_args = self.concretize_vec(type_args, subst, callee.span)?;
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    self.lower_builtin_call(*builtin, &concrete_args, largs, wasm_ty)
                }
                TypedExprKind::RecordCtorRef {
                    record_name,
                    type_args,
                } => {
                    let concrete_args = self.concretize_vec(type_args, subst, callee.span)?;
                    let record_id = self.intern_record(record_name, &concrete_args)?;
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::MakeRecord {
                            record_id,
                            args: largs,
                        },
                        wasm_ty,
                    })
                }
                TypedExprKind::VariantCtorRef {
                    adt_name,
                    variant_idx,
                    type_args,
                    ..
                } => {
                    let concrete_args = self.concretize_vec(type_args, subst, callee.span)?;
                    let adt_id = self.intern_adt(adt_name, &concrete_args)?;
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::MakeVariant {
                            adt_id,
                            variant_idx: *variant_idx,
                            args: largs,
                        },
                        wasm_ty,
                    })
                }
                _ => {
                    let lcallee = self.lower_expr(callee, subst, scope, ctx)?;
                    let Some(WasmValType::ClosureRef(sig_id)) = lcallee.wasm_ty else {
                        return Err(CompileError::new(
                            "lower",
                            "internal error: indirect callee is not a closure",
                            callee.span,
                        ));
                    };
                    let callee_local = ctx.alloc_local(WasmValType::ClosureRef(sig_id));
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::CallClosure {
                            sig_id,
                            callee: Box::new(lcallee),
                            callee_local,
                            args: largs,
                        },
                        wasm_ty,
                    })
                }
            },
        }
    }

    pub(super) fn lower_pattern(
        &mut self,
        pat: &TypedPattern,
        subst: &HashMap<TypeVarId, ConcreteType>,
        scope: &mut ScopeMap<String, ScopeBinding>,
        ctx: &mut FuncBuildCtx,
    ) -> Result<LoweredPattern, CompileError> {
        let cty = self.concretize(&pat.ty, subst, pat.span)?;
        match &pat.kind {
            TypedPatternKind::Wildcard | TypedPatternKind::NilLit => Ok(LoweredPattern::Wildcard),
            TypedPatternKind::Var(name) => {
                if let Some(wty) = self.to_wasm_type(&cty)? {
                    let lid = ctx.alloc_local(wty);
                    scope.insert(name.clone(), ScopeBinding::Local(lid, cty));
                    Ok(LoweredPattern::Bind(Some(lid)))
                } else {
                    scope.insert(name.clone(), ScopeBinding::Unit);
                    Ok(LoweredPattern::Bind(None))
                }
            }
            TypedPatternKind::IntLit(v) => match cty {
                ConcreteType::I32 => {
                    let val = i32::try_from(*v).map_err(|_| {
                        CompileError::new(
                            "lower",
                            format!("integer pattern `{v}` out of range for `i32`"),
                            pat.span,
                        )
                    })?;
                    Ok(LoweredPattern::I32Lit(val))
                }
                ConcreteType::I64 => {
                    let val = i64::try_from(*v).map_err(|_| {
                        CompileError::new(
                            "lower",
                            format!("integer pattern `{v}` out of range for `i64`"),
                            pat.span,
                        )
                    })?;
                    Ok(LoweredPattern::I64Lit(val))
                }
                _ => Err(CompileError::new(
                    "lower",
                    format!("internal error: integer pattern with non-integer type `{cty}`"),
                    pat.span,
                )),
            },
            TypedPatternKind::FloatLit(v) => match cty {
                ConcreteType::F32 => {
                    let val = *v as f32;
                    if !val.is_finite() {
                        return Err(CompileError::new(
                            "lower",
                            format!("float pattern `{v:?}` out of range for `f32`"),
                            pat.span,
                        ));
                    }
                    Ok(LoweredPattern::F32Lit(val))
                }
                ConcreteType::F64 => Ok(LoweredPattern::F64Lit(*v)),
                _ => Err(CompileError::new(
                    "lower",
                    format!("internal error: float pattern with non-float type `{cty}`"),
                    pat.span,
                )),
            },
            TypedPatternKind::BoolLit(b) => Ok(LoweredPattern::I32Lit(if *b { 1 } else { 0 })),
            TypedPatternKind::CharLit(c) => Ok(LoweredPattern::I32Lit(*c as u32 as i32)),
            TypedPatternKind::StrLit(s) => {
                let id = self.intern_str_lit(s);
                Ok(LoweredPattern::StrLit(id))
            }
            TypedPatternKind::Tuple(subpats) => {
                let Some(WasmValType::TupleRef(tuple_id)) = self.to_wasm_type(&cty)? else {
                    unreachable!("tuple pattern must have TupleRef type");
                };
                let field_map = self.tuples[tuple_id.0].field_map.clone();
                let wasm_fields = self.tuples[tuple_id.0].fields.clone();
                let fields =
                    self.lower_subpatterns(subpats, &field_map, &wasm_fields, subst, scope, ctx)?;
                Ok(LoweredPattern::Tuple { tuple_id, fields })
            }
            TypedPatternKind::Record {
                record_name,
                type_args,
                args,
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, pat.span)?;
                let record_id = self.intern_record(record_name, &concrete_args)?;
                let field_map = self.records[record_id.0].field_map.clone();
                let wasm_fields = self.records[record_id.0].fields.clone();
                let fields =
                    self.lower_subpatterns(args, &field_map, &wasm_fields, subst, scope, ctx)?;
                Ok(LoweredPattern::Record { record_id, fields })
            }
            TypedPatternKind::Variant {
                adt_name,
                variant_idx,
                type_args,
                args,
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, pat.span)?;
                let adt_id = self.intern_adt(adt_name, &concrete_args)?;
                let field_map = self.adts[adt_id.0].variants[*variant_idx].field_map.clone();
                let wasm_fields = self.adts[adt_id.0].variants[*variant_idx].fields.clone();
                let fields =
                    self.lower_subpatterns(args, &field_map, &wasm_fields, subst, scope, ctx)?;
                let needs_casted = fields
                    .iter()
                    .any(|(wf, _, sp)| wf.is_some() && !matches!(sp, LoweredPattern::Wildcard));
                let casted_local = if needs_casted {
                    Some(ctx.alloc_local(WasmValType::AdtVariantRef(adt_id, *variant_idx)))
                } else {
                    None
                };
                Ok(LoweredPattern::Variant {
                    adt_id,
                    variant_idx: *variant_idx,
                    casted_local,
                    fields,
                })
            }
        }
    }

    pub(super) fn lower_subpatterns(
        &mut self,
        subpats: &[TypedPattern],
        field_map: &[Option<usize>],
        wasm_fields: &[WasmValType],
        subst: &HashMap<TypeVarId, ConcreteType>,
        scope: &mut ScopeMap<String, ScopeBinding>,
        ctx: &mut FuncBuildCtx,
    ) -> Result<Vec<LoweredSubPattern>, CompileError> {
        let mut out = Vec::with_capacity(subpats.len());
        for (idx, sp) in subpats.iter().enumerate() {
            let wf = field_map[idx];
            let lowered_sp = self.lower_pattern(sp, subst, scope, ctx)?;
            let sub_local = match (wf, &lowered_sp) {
                (Some(widx), pat) if !matches!(pat, LoweredPattern::Wildcard) => {
                    Some(ctx.alloc_local(wasm_fields[widx]))
                }
                _ => None,
            };
            out.push((wf, sub_local, lowered_sp));
        }
        Ok(out)
    }

    pub(super) fn lower_builtin_call(
        &mut self,
        builtin: Builtin,
        concrete_args: &[ConcreteType],
        args: Vec<LoweredExpr>,
        wasm_ty: Option<WasmValType>,
    ) -> Result<LoweredExpr, CompileError> {
        match builtin {
            Builtin::ArrayLen => {
                let target = self.intern_array_target(&concrete_args[0])?;
                let arg = args.into_iter().next().unwrap();
                Ok(LoweredExpr {
                    kind: LoweredExprKind::ArrayLen {
                        target,
                        arg: Box::new(arg),
                    },
                    wasm_ty,
                })
            }
            Builtin::ArrayMake
            | Builtin::ArrayMakeUniq
            | Builtin::ArrayCloneUniq
            | Builtin::ArrayInit
            | Builtin::ArrayGet
            | Builtin::ArraySet
            | Builtin::ArraySetInPlace
            | Builtin::ArraySwapInPlace
            | Builtin::ArraySlice
            | Builtin::ArrayConcat
            | Builtin::ArrayPush
            | Builtin::ArrayInsert
            | Builtin::ArrayRemove => {
                let elem_cty = &concrete_args[0];
                let target = self.intern_array_target(elem_cty)?;
                let helper = match builtin {
                    Builtin::ArrayMake | Builtin::ArrayMakeUniq => ArrayHelper::Make(target),
                    Builtin::ArrayCloneUniq => ArrayHelper::Clone(target),
                    Builtin::ArrayInit => {
                        let sig_id = self.intern_closure_sig(&[ConcreteType::I64], elem_cty)?;
                        ArrayHelper::Init(target, sig_id)
                    }
                    Builtin::ArrayGet => ArrayHelper::Get(target),
                    Builtin::ArraySet => ArrayHelper::Set(target),
                    Builtin::ArraySetInPlace => ArrayHelper::SetInPlace(target),
                    Builtin::ArraySwapInPlace => ArrayHelper::SwapInPlace(target),
                    Builtin::ArraySlice => ArrayHelper::Slice(target),
                    Builtin::ArrayConcat => ArrayHelper::Concat(target),
                    Builtin::ArrayPush => ArrayHelper::Push(target),
                    Builtin::ArrayInsert => ArrayHelper::Insert(target),
                    Builtin::ArrayRemove => ArrayHelper::Remove(target),
                    _ => unreachable!(),
                };
                self.register_array_helper(helper);
                Ok(LoweredExpr {
                    kind: LoweredExprKind::ArrayHelperCall { helper, args },
                    wasm_ty,
                })
            }
            _ => {
                let operand_ty = concrete_args.first().cloned().unwrap_or(ConcreteType::Unit);
                if matches!(
                    builtin,
                    Builtin::StrLen
                        | Builtin::StrByteAt
                        | Builtin::StrConcat
                        | Builtin::StrSlice
                        | Builtin::PrintStr
                        | Builtin::Println
                        | Builtin::BytesFromStr
                        | Builtin::BytesToStr
                ) || operand_ty == ConcreteType::Str
                {
                    self.uses_strings = true;
                }
                if matches!(
                    builtin,
                    Builtin::BytesEmpty
                        | Builtin::BytesLen
                        | Builtin::BytesGet
                        | Builtin::BytesGetI32Le
                        | Builtin::BytesGetI32Be
                        | Builtin::BytesGetI64Le
                        | Builtin::BytesGetI64Be
                        | Builtin::BytesSlice
                        | Builtin::BytesConcat
                        | Builtin::BytesFromStr
                        | Builtin::BytesValidUtf8
                        | Builtin::BytesToStr
                        | Builtin::BytesMakeUniq
                        | Builtin::BytesCloneUniq
                        | Builtin::BytesSetInPlace
                        | Builtin::BytesSwapInPlace
                ) || operand_ty == ConcreteType::Bytes
                {
                    self.uses_bytes = true;
                }
                if matches!(
                    builtin,
                    Builtin::BytesBuilderNew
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
                        | Builtin::BytesBuilderFreeze
                ) {
                    self.uses_bytes_builder = true;
                }
                if builtin == Builtin::Hash {
                    match operand_ty {
                        ConcreteType::I32
                        | ConcreteType::I64
                        | ConcreteType::Bool
                        | ConcreteType::Char => self.uses_hash_i64 = true,
                        ConcreteType::Str => {
                            self.uses_hash_str = true;
                            self.uses_strings = true;
                        }
                        ConcreteType::Bytes => {
                            self.uses_hash_bytes = true;
                            self.uses_bytes = true;
                        }
                        ConcreteType::Unit => {}
                        _ => unreachable!("invalid operand type for hash: {operand_ty}"),
                    }
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::BuiltinOp {
                        builtin,
                        operand_ty,
                        args,
                    },
                    wasm_ty,
                })
            }
        }
    }
}
