use std::collections::{HashMap, HashSet};

use crate::span::{CompileError, Span};
use crate::typecheck::{Builtin, TypedDefn, TypedExpr, TypedExprKind, TypedProgram};
use crate::types::{ConcreteType, Constraint, Type, TypeVarId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SigId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubtypeId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FuncId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WasmValType {
    I32,
    I64,
    F32,
    F64,
    ClosureRef(SigId),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClosureSig {
    pub id: SigId,
    pub params: Vec<WasmValType>,
    pub ret: Option<WasmValType>,
}

#[derive(Debug, Clone)]
pub struct ClosureSubtype {
    pub id: SubtypeId,
    pub sig_id: SigId,
    pub fields: Vec<WasmValType>,
}

#[derive(Debug, Clone)]
pub struct ClosureEnvInfo {
    pub env_local: LocalId,
    pub sig_id: SigId,
    pub subtype_id: SubtypeId,
}

#[derive(Debug, Clone)]
pub struct LoweredFunc {
    pub id: FuncId,
    pub name: String,
    pub env: Option<ClosureEnvInfo>,
    /// Non-unit user parameters (excluding `$env`).
    pub params: Vec<(LocalId, WasmValType)>,
    /// Local variables declared in the body (excluding params and `$env`).
    pub locals: Vec<(LocalId, WasmValType)>,
    pub ret: Option<WasmValType>,
    pub body: Vec<LoweredExpr>,
}

#[derive(Debug, Clone)]
pub struct LoweredExpr {
    pub kind: LoweredExprKind,
    pub wasm_ty: Option<WasmValType>,
}

#[derive(Debug, Clone)]
pub enum LoweredExprKind {
    Unit,
    I32Const(i32),
    I64Const(i64),
    F32Const(f32),
    F64Const(f64),
    LocalGet(LocalId),
    LoadCapture {
        env_local: LocalId,
        subtype_id: SubtypeId,
        field_index: usize,
    },
    Let {
        bindings: Vec<(Option<LocalId>, LoweredExpr)>,
        body: Vec<LoweredExpr>,
    },
    If {
        cond: Box<LoweredExpr>,
        then_br: Box<LoweredExpr>,
        else_br: Box<LoweredExpr>,
    },
    Do(Vec<LoweredExpr>),
    BuiltinOp {
        builtin: Builtin,
        operand_ty: ConcreteType,
        args: Vec<LoweredExpr>,
    },
    CallDirect {
        func_id: FuncId,
        args: Vec<LoweredExpr>,
    },
    CallClosure {
        sig_id: SigId,
        callee: Box<LoweredExpr>,
        callee_local: LocalId,
        args: Vec<LoweredExpr>,
    },
    MakeClosure {
        subtype_id: SubtypeId,
        func_id: FuncId,
        captures: Vec<LoweredExpr>,
    },
}

#[derive(Debug, Clone)]
pub struct LoweredModule {
    pub closure_sigs: Vec<ClosureSig>,
    pub closure_subtypes: Vec<ClosureSubtype>,
    pub funcs: Vec<LoweredFunc>,
    pub declared_funcs: Vec<FuncId>,
    pub main_func: FuncId,
}

pub fn lower(program: &TypedProgram) -> Result<LoweredModule, CompileError> {
    let mut lowerer = Lowerer::new(program);
    let main_func = lowerer.monomorphize_defn("main", &[], program.defns["main"].span)?;
    Ok(LoweredModule {
        closure_sigs: lowerer.closure_sigs,
        closure_subtypes: lowerer.closure_subtypes,
        funcs: lowerer.funcs,
        declared_funcs: lowerer.declared_funcs,
        main_func,
    })
}

#[derive(Clone)]
enum ScopeBinding {
    Unit,
    Local(LocalId, ConcreteType),
    Capture {
        index: usize,
        ty: ConcreteType,
        env_local: LocalId,
        subtype_id: SubtypeId,
    },
}

struct FuncBuildCtx {
    next_local: usize,
    locals: Vec<(LocalId, WasmValType)>,
}

impl FuncBuildCtx {
    fn new() -> Self {
        Self {
            next_local: 0,
            locals: Vec::new(),
        }
    }

    fn alloc_param(&mut self) -> LocalId {
        let id = LocalId(self.next_local);
        self.next_local += 1;
        id
    }

    fn alloc_local(&mut self, ty: WasmValType) -> LocalId {
        let id = LocalId(self.next_local);
        self.next_local += 1;
        self.locals.push((id, ty));
        id
    }
}

struct Lowerer<'a> {
    program: &'a TypedProgram,
    closure_sigs: Vec<ClosureSig>,
    sig_intern: HashMap<(Vec<WasmValType>, Option<WasmValType>), SigId>,
    closure_subtypes: Vec<ClosureSubtype>,
    funcs: Vec<LoweredFunc>,
    declared_funcs: Vec<FuncId>,
    declared_set: HashSet<FuncId>,
    mono_cache: HashMap<(String, Vec<ConcreteType>), FuncId>,
    defn_wrapper_cache: HashMap<FuncId, (SubtypeId, FuncId)>,
    builtin_wrapper_cache: HashMap<(Builtin, Vec<ConcreteType>), (SubtypeId, FuncId)>,
    lambda_counter: usize,
}

impl<'a> Lowerer<'a> {
    fn new(program: &'a TypedProgram) -> Self {
        Self {
            program,
            closure_sigs: Vec::new(),
            sig_intern: HashMap::new(),
            closure_subtypes: Vec::new(),
            funcs: Vec::new(),
            declared_funcs: Vec::new(),
            declared_set: HashSet::new(),
            mono_cache: HashMap::new(),
            defn_wrapper_cache: HashMap::new(),
            builtin_wrapper_cache: HashMap::new(),
            lambda_counter: 0,
        }
    }

    fn declare_func(&mut self, id: FuncId) {
        if self.declared_set.insert(id) {
            self.declared_funcs.push(id);
        }
    }

    fn alloc_func_slot(&mut self, name: String) -> FuncId {
        let id = FuncId(self.funcs.len());
        self.funcs.push(LoweredFunc {
            id,
            name,
            env: None,
            params: Vec::new(),
            locals: Vec::new(),
            ret: None,
            body: Vec::new(),
        });
        id
    }

    fn intern_closure_sig(
        &mut self,
        params: &[ConcreteType],
        ret: &ConcreteType,
    ) -> SigId {
        let wasm_params: Vec<WasmValType> = params
            .iter()
            .filter_map(|p| self.to_wasm_type(p))
            .collect();
        let wasm_ret = self.to_wasm_type(ret);
        let key = (wasm_params.clone(), wasm_ret);
        if let Some(&id) = self.sig_intern.get(&key) {
            return id;
        }
        let id = SigId(self.closure_sigs.len());
        self.closure_sigs.push(ClosureSig {
            id,
            params: wasm_params,
            ret: wasm_ret,
        });
        self.sig_intern.insert(key, id);
        id
    }

    fn alloc_subtype(&mut self, sig_id: SigId, fields: Vec<WasmValType>) -> SubtypeId {
        let id = SubtypeId(self.closure_subtypes.len());
        self.closure_subtypes.push(ClosureSubtype { id, sig_id, fields });
        id
    }

    fn to_wasm_type(&mut self, ty: &ConcreteType) -> Option<WasmValType> {
        match ty {
            ConcreteType::I32 | ConcreteType::Bool | ConcreteType::Char => Some(WasmValType::I32),
            ConcreteType::I64 => Some(WasmValType::I64),
            ConcreteType::F32 => Some(WasmValType::F32),
            ConcreteType::F64 => Some(WasmValType::F64),
            ConcreteType::Unit => None,
            ConcreteType::Func(params, ret) => {
                let sig = self.intern_closure_sig(params, ret);
                Some(WasmValType::ClosureRef(sig))
            }
        }
    }

    fn concretize(
        &self,
        ty: &Type,
        subst: &HashMap<TypeVarId, ConcreteType>,
        span: Span,
    ) -> Result<ConcreteType, CompileError> {
        match ty {
            Type::Prim(p) => Ok(ConcreteType::from_prim(*p)),
            Type::Func(params, ret) => {
                let mut cps = Vec::with_capacity(params.len());
                for p in params {
                    cps.push(self.concretize(p, subst, span)?);
                }
                let cr = self.concretize(ret, subst, span)?;
                Ok(ConcreteType::Func(cps, Box::new(cr)))
            }
            Type::Var(id) => {
                if let Some(ct) = subst.get(id) {
                    return Ok(ct.clone());
                }
                let constraint = self
                    .program
                    .var_constraints
                    .get(id)
                    .copied()
                    .unwrap_or(Constraint::Any);
                if let Some(prim) = constraint.default_prim() {
                    Ok(ConcreteType::from_prim(prim))
                } else {
                    Err(CompileError::new(
                        "lower",
                        format!(
                            "ambiguous type variable `'t{}` (constraint `{constraint}`); add a type annotation",
                            id.0
                        ),
                        span,
                    ))
                }
            }
        }
    }

    fn monomorphize_defn(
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
            sanitize_ident(name)
        } else {
            let suffix: Vec<String> = type_args.iter().map(|t| t.mangle()).collect();
            format!("{}__{}", sanitize_ident(name), suffix.join("__"))
        };

        let func_id = self.alloc_func_slot(mangled);
        self.mono_cache.insert(key, func_id);

        let mut ctx = FuncBuildCtx::new();
        let mut scope = HashMap::new();
        let mut wasm_params = Vec::new();

        for (pname, pty) in &defn.params {
            let cty = self.concretize(pty, &subst, defn.span)?;
            if let Some(wty) = self.to_wasm_type(&cty) {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                scope.insert(pname.clone(), ScopeBinding::Local(lid, cty));
            } else {
                scope.insert(pname.clone(), ScopeBinding::Unit);
            }
        }

        let ret_cty = self.concretize(&defn.ret_ty, &subst, defn.span)?;
        let wasm_ret = self.to_wasm_type(&ret_cty);

        let mut lowered_body = Vec::with_capacity(defn.body.len());
        for expr in &defn.body {
            lowered_body.push(self.lower_expr(expr, &subst, &scope, &mut ctx)?);
        }

        let func = &mut self.funcs[func_id.0];
        func.params = wasm_params;
        func.locals = ctx.locals;
        func.ret = wasm_ret;
        func.body = lowered_body;

        Ok(func_id)
    }

    fn lower_expr(
        &mut self,
        expr: &TypedExpr,
        subst: &HashMap<TypeVarId, ConcreteType>,
        scope: &HashMap<String, ScopeBinding>,
        ctx: &mut FuncBuildCtx,
    ) -> Result<LoweredExpr, CompileError> {
        let cty = self.concretize(&expr.ty, subst, expr.span)?;
        let wasm_ty = self.to_wasm_type(&cty);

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
                ConcreteType::F32 => Ok(LoweredExpr {
                    kind: LoweredExprKind::F32Const(*v as f32),
                    wasm_ty,
                }),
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
            TypedExprKind::NilLit => Ok(LoweredExpr {
                kind: LoweredExprKind::Unit,
                wasm_ty: None,
            }),
            TypedExprKind::LocalVar(name) => match &scope[name] {
                ScopeBinding::Unit => Ok(LoweredExpr {
                    kind: LoweredExprKind::Unit,
                    wasm_ty: None,
                }),
                ScopeBinding::Local(lid, _) => Ok(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(*lid),
                    wasm_ty,
                }),
                ScopeBinding::Capture {
                    index,
                    env_local,
                    subtype_id,
                    ..
                } => Ok(LoweredExpr {
                    kind: LoweredExprKind::LoadCapture {
                        env_local: *env_local,
                        subtype_id: *subtype_id,
                        field_index: *index + 1, // field 0 is `$code`
                    },
                    wasm_ty,
                }),
            },
            TypedExprKind::DefnRef { name, type_args } => {
                // Top-level defn used as a first-class value -> wrap in zero-capture closure
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let target_func = self.monomorphize_defn(name, &concrete_args, expr.span)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("defn ref must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_defn_wrapper(target_func, param_tys, ret_ty);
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
                // Builtin used as a first-class value -> wrap in zero-capture closure
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("builtin ref must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_builtin_wrapper(*builtin, &concrete_args, param_tys, ret_ty);
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeClosure {
                        subtype_id,
                        func_id: wrapper_func,
                        captures: vec![],
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Let { bindings, body } => {
                let mut inner_scope = scope.clone();
                let mut lowered_bindings = Vec::with_capacity(bindings.len());
                for (bname, bty, binit) in bindings {
                    let bcty = self.concretize(bty, subst, binit.span)?;
                    let lowered_init = self.lower_expr(binit, subst, &inner_scope, ctx)?;
                    if let Some(bwty) = self.to_wasm_type(&bcty) {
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
                    lowered_body.push(self.lower_expr(e, subst, &inner_scope, ctx)?);
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::Let {
                        bindings: lowered_bindings,
                        body: lowered_body,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Fn {
                params,
                ret_ty,
                body,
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
            TypedExprKind::Call { callee, args } => {
                // Direct call optimization for known `defn` and built-in ops
                match &callee.kind {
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
                        let operand_ty = concrete_args.first().cloned().unwrap_or(ConcreteType::Unit);
                        let mut largs = Vec::with_capacity(args.len());
                        for a in args {
                            largs.push(self.lower_expr(a, subst, scope, ctx)?);
                        }
                        Ok(LoweredExpr {
                            kind: LoweredExprKind::BuiltinOp {
                                builtin: *builtin,
                                operand_ty,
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
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_lambda(
        &mut self,
        params: &[(String, Type)],
        ret_ty: &Type,
        body: &[TypedExpr],
        span: Span,
        subst: &HashMap<TypeVarId, ConcreteType>,
        outer_scope: &HashMap<String, ScopeBinding>,
        wasm_ty: Option<WasmValType>,
    ) -> Result<LoweredExpr, CompileError> {
        let mut param_ctys = Vec::with_capacity(params.len());
        for (_, pty) in params {
            param_ctys.push(self.concretize(pty, subst, span)?);
        }
        let ret_cty = self.concretize(ret_ty, subst, span)?;
        let sig_id = self.intern_closure_sig(&param_ctys, &ret_cty);

        // Collect free local variables referenced in the lambda body
        let mut bound: HashSet<String> = params.iter().map(|(n, _)| n.clone()).collect();
        let mut free_vars = Vec::new();
        for e in body {
            collect_free_locals(e, &mut bound, &mut free_vars);
        }

        // Build capture expressions (evaluated in outer function) & inner capture fields
        let mut cap_exprs = Vec::new();
        let mut cap_wasm_fields = Vec::new();
        let mut inner_captures: Vec<(String, Option<(usize, ConcreteType)>)> = Vec::new();

        for fv in free_vars {
            match &outer_scope[&fv] {
                ScopeBinding::Unit => {
                    inner_captures.push((fv, None));
                }
                ScopeBinding::Local(lid, cty) => {
                    let wty = self.to_wasm_type(cty).unwrap();
                    let idx = cap_wasm_fields.len();
                    cap_wasm_fields.push(wty);
                    cap_exprs.push(LoweredExpr {
                        kind: LoweredExprKind::LocalGet(*lid),
                        wasm_ty: Some(wty),
                    });
                    inner_captures.push((fv, Some((idx, cty.clone()))));
                }
                ScopeBinding::Capture {
                    index,
                    ty,
                    env_local,
                    subtype_id,
                } => {
                    let wty = self.to_wasm_type(ty).unwrap();
                    let idx = cap_wasm_fields.len();
                    cap_wasm_fields.push(wty);
                    cap_exprs.push(LoweredExpr {
                        kind: LoweredExprKind::LoadCapture {
                            env_local: *env_local,
                            subtype_id: *subtype_id,
                            field_index: *index + 1,
                        },
                        wasm_ty: Some(wty),
                    });
                    inner_captures.push((fv, Some((idx, ty.clone()))));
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

        let mut inner_scope = HashMap::new();
        for (name, cap_opt) in inner_captures {
            match cap_opt {
                None => {
                    inner_scope.insert(name, ScopeBinding::Unit);
                }
                Some((idx, cty)) => {
                    inner_scope.insert(
                        name,
                        ScopeBinding::Capture {
                            index: idx,
                            ty: cty,
                            env_local,
                            subtype_id,
                        },
                    );
                }
            }
        }

        let mut wasm_params = Vec::new();
        for ((pname, _), cty) in params.iter().zip(param_ctys.into_iter()) {
            if let Some(wty) = self.to_wasm_type(&cty) {
                let lid = inner_ctx.alloc_param();
                wasm_params.push((lid, wty));
                inner_scope.insert(pname.clone(), ScopeBinding::Local(lid, cty));
            } else {
                inner_scope.insert(pname.clone(), ScopeBinding::Unit);
            }
        }

        let wasm_ret = self.to_wasm_type(&ret_cty);
        let mut lowered_body = Vec::with_capacity(body.len());
        for e in body {
            lowered_body.push(self.lower_expr(e, subst, &inner_scope, &mut inner_ctx)?);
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

    fn get_or_make_defn_wrapper(
        &mut self,
        target_func: FuncId,
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> (SubtypeId, FuncId) {
        if let Some(&cached) = self.defn_wrapper_cache.get(&target_func) {
            return cached;
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty);
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let target_name = self.funcs[target_func.0].name.clone();
        let wrapper_id = self.alloc_func_slot(format!("wrap_{target_name}"));
        self.declare_func(wrapper_id);

        let mut ctx = FuncBuildCtx::new();
        let env_local = ctx.alloc_param();
        let mut wasm_params = Vec::new();
        let mut call_args = Vec::new();

        for pty in param_tys {
            if let Some(wty) = self.to_wasm_type(pty) {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                call_args.push(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(lid),
                    wasm_ty: Some(wty),
                });
            }
        }
        let wasm_ret = self.to_wasm_type(ret_ty);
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
        (subtype_id, wrapper_id)
    }

    fn get_or_make_builtin_wrapper(
        &mut self,
        builtin: Builtin,
        concrete_args: &[ConcreteType],
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> (SubtypeId, FuncId) {
        let key = (builtin, concrete_args.to_vec());
        if let Some(&cached) = self.builtin_wrapper_cache.get(&key) {
            return cached;
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty);
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let suffix: Vec<String> = concrete_args.iter().map(|t| t.mangle()).collect();
        let name = if suffix.is_empty() {
            format!("wrap_builtin_{}", sanitize_ident(builtin.name()))
        } else {
            format!(
                "wrap_builtin_{}__{}",
                sanitize_ident(builtin.name()),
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
            if let Some(wty) = self.to_wasm_type(pty) {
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
        let wasm_ret = self.to_wasm_type(ret_ty);
        let operand_ty = concrete_args
            .first()
            .cloned()
            .unwrap_or(ConcreteType::Unit);
        let body = vec![LoweredExpr {
            kind: LoweredExprKind::BuiltinOp {
                builtin,
                operand_ty,
                args: op_args,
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

        self.builtin_wrapper_cache
            .insert(key, (subtype_id, wrapper_id));
        (subtype_id, wrapper_id)
    }

    fn concretize_vec(
        &self,
        tys: &[Type],
        subst: &HashMap<TypeVarId, ConcreteType>,
        span: Span,
    ) -> Result<Vec<ConcreteType>, CompileError> {
        let mut out = Vec::with_capacity(tys.len());
        for t in tys {
            out.push(self.concretize(t, subst, span)?);
        }
        Ok(out)
    }
}

fn collect_free_locals(
    expr: &TypedExpr,
    bound: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    match &expr.kind {
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::NilLit
        | TypedExprKind::DefnRef { .. }
        | TypedExprKind::BuiltinRef { .. } => {}
        TypedExprKind::LocalVar(name) => {
            if !bound.contains(name) && !out.contains(name) {
                out.push(name.clone());
            }
        }
        TypedExprKind::Let { bindings, body } => {
            let mut inner_bound = bound.clone();
            for (bname, _, binit) in bindings {
                collect_free_locals(binit, &mut inner_bound, out);
                inner_bound.insert(bname.clone());
            }
            for e in body {
                collect_free_locals(e, &mut inner_bound, out);
            }
        }
        TypedExprKind::Fn { params, body, .. } => {
            let mut inner_bound = bound.clone();
            for (pname, _) in params {
                inner_bound.insert(pname.clone());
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
    }
}

pub fn sanitize_ident(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' => out.push(ch),
            '-' => out.push('_'),
            '+' => out.push_str("add"),
            '*' => out.push_str("mul"),
            '/' => out.push_str("div"),
            '%' => out.push_str("rem"),
            '=' => out.push_str("eq"),
            '!' => out.push_str("_bang"),
            '?' => out.push_str("_q"),
            '<' => out.push_str("lt"),
            '>' => out.push_str("gt"),
            _ => out.push_str(&format!("u{:x}", ch as u32)),
        }
    }
    if out.is_empty() || out.as_bytes()[0].is_ascii_digit() {
        out.insert(0, '_');
    }
    out
}
