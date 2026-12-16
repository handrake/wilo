use std::collections::{HashMap, HashSet};

use crate::ast::{Defn, Expr, FloatWidth, IntWidth, PrimType, Program, TypeExpr};
use crate::span::{CompileError, Span, Spanned};
use crate::types::{Constraint, Scheme, Type, TypeVarId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Builtin {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Not,
    PrintChar,
    PrintI64,
    ClockNs,
    Assert,
}

impl Builtin {
    pub fn from_name(name: &str) -> Option<Builtin> {
        match name {
            "+" => Some(Builtin::Add),
            "-" => Some(Builtin::Sub),
            "*" => Some(Builtin::Mul),
            "/" => Some(Builtin::Div),
            "%" => Some(Builtin::Rem),
            "=" => Some(Builtin::Eq),
            "!=" => Some(Builtin::Ne),
            "<" => Some(Builtin::Lt),
            "<=" => Some(Builtin::Le),
            ">" => Some(Builtin::Gt),
            ">=" => Some(Builtin::Ge),
            "not" => Some(Builtin::Not),
            "print-char" => Some(Builtin::PrintChar),
            "print-i64" => Some(Builtin::PrintI64),
            "clock-ns" => Some(Builtin::ClockNs),
            "assert" => Some(Builtin::Assert),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Builtin::Add => "+",
            Builtin::Sub => "-",
            Builtin::Mul => "*",
            Builtin::Div => "/",
            Builtin::Rem => "%",
            Builtin::Neg => "neg",
            Builtin::Eq => "=",
            Builtin::Ne => "!=",
            Builtin::Lt => "<",
            Builtin::Le => "<=",
            Builtin::Gt => ">",
            Builtin::Ge => ">=",
            Builtin::Not => "not",
            Builtin::PrintChar => "print-char",
            Builtin::PrintI64 => "print-i64",
            Builtin::ClockNs => "clock-ns",
            Builtin::Assert => "assert",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TypedProgram {
    pub defns: HashMap<String, TypedDefn>,
    pub defn_order: Vec<String>,
    pub var_constraints: HashMap<TypeVarId, Constraint>,
}

#[derive(Debug, Clone)]
pub struct TypedDefn {
    pub name: String,
    pub scheme: Scheme,
    pub params: Vec<(String, Type)>,
    pub ret_ty: Type,
    pub body: Vec<TypedExpr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypedExpr {
    pub kind: TypedExprKind,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypedExprKind {
    IntLit(i128),
    FloatLit(f64),
    BoolLit(bool),
    CharLit(char),
    NilLit,
    LocalVar(String),
    DefnRef {
        name: String,
        type_args: Vec<Type>,
    },
    BuiltinRef {
        builtin: Builtin,
        type_args: Vec<Type>,
    },
    Let {
        bindings: Vec<(String, Type, TypedExpr)>,
        body: Vec<TypedExpr>,
    },
    Fn {
        params: Vec<(String, Type)>,
        ret_ty: Type,
        body: Vec<TypedExpr>,
    },
    If {
        cond: Box<TypedExpr>,
        then_br: Box<TypedExpr>,
        else_br: Box<TypedExpr>,
    },
    Do(Vec<TypedExpr>),
    Call {
        callee: Box<TypedExpr>,
        args: Vec<TypedExpr>,
    },
}

#[derive(Clone)]
enum VarState {
    Unbound(Constraint),
    Bound(Type),
}

#[derive(Clone)]
enum EnvEntry {
    Local(Type),
    SameSccDefn { name: String, ty: Type },
    PolyDefn { name: String, scheme: Scheme },
}

pub fn typecheck(program: &Program) -> Result<TypedProgram, CompileError> {
    let mut checker = TypeChecker::new();
    checker.check_program(program)
}

struct TypeChecker {
    vars: Vec<VarState>,
    global_env: HashMap<String, EnvEntry>,
}

impl TypeChecker {
    fn new() -> Self {
        Self {
            vars: Vec::new(),
            global_env: HashMap::new(),
        }
    }

    fn fresh_var(&mut self, constraint: Constraint) -> TypeVarId {
        let id = TypeVarId(self.vars.len());
        self.vars.push(VarState::Unbound(constraint));
        id
    }

    fn fresh_ty(&mut self, constraint: Constraint) -> Type {
        Type::Var(self.fresh_var(constraint))
    }

    fn resolve_shallow(&mut self, ty: &Type) -> Type {
        match ty {
            Type::Var(id) => match self.vars[id.0].clone() {
                VarState::Unbound(_) => Type::Var(*id),
                VarState::Bound(next) => {
                    let resolved = self.resolve_shallow(&next);
                    self.vars[id.0] = VarState::Bound(resolved.clone());
                    resolved
                }
            },
            _ => ty.clone(),
        }
    }

    fn resolve_deep(&mut self, ty: &Type) -> Type {
        match self.resolve_shallow(ty) {
            Type::Prim(p) => Type::Prim(p),
            Type::Var(id) => Type::Var(id),
            Type::Func(params, ret) => {
                let ps = params.iter().map(|p| self.resolve_deep(p)).collect();
                let r = self.resolve_deep(&ret);
                Type::Func(ps, Box::new(r))
            }
        }
    }

    fn var_constraint(&self, id: TypeVarId) -> Constraint {
        match &self.vars[id.0] {
            VarState::Unbound(c) => *c,
            VarState::Bound(_) => Constraint::Any,
        }
    }

    fn occurs(&mut self, needle: TypeVarId, ty: &Type) -> bool {
        match self.resolve_shallow(ty) {
            Type::Prim(_) => false,
            Type::Var(id) => id == needle,
            Type::Func(params, ret) => {
                params.iter().any(|p| self.occurs(needle, p)) || self.occurs(needle, &ret)
            }
        }
    }

    fn unify(&mut self, a: &Type, b: &Type, span: Span) -> Result<(), CompileError> {
        let ta = self.resolve_shallow(a);
        let tb = self.resolve_shallow(b);
        match (ta, tb) {
            (Type::Prim(p1), Type::Prim(p2)) if p1 == p2 => Ok(()),
            (Type::Var(v1), Type::Var(v2)) if v1 == v2 => Ok(()),
            (Type::Var(v1), Type::Var(v2)) => {
                let c1 = self.var_constraint(v1);
                let c2 = self.var_constraint(v2);
                let Some(inter) = c1.intersect(c2) else {
                    return Err(CompileError::new(
                        "type",
                        format!("incompatible constraints `{c1}` and `{c2}`"),
                        span,
                    ));
                };
                self.vars[v2.0] = VarState::Unbound(inter);
                self.vars[v1.0] = VarState::Bound(Type::Var(v2));
                Ok(())
            }
            (Type::Var(v), other) | (other, Type::Var(v)) => {
                if self.occurs(v, &other) {
                    let resolved = self.resolve_deep(&other);
                    return Err(CompileError::new(
                        "type",
                        format!("infinite type: `'t{}` occurs in `{resolved}`", v.0),
                        span,
                    ));
                }
                let c = self.var_constraint(v);
                match &other {
                    Type::Prim(p) => {
                        if !c.allows_prim(*p) {
                            return Err(CompileError::new(
                                "type",
                                format!("type `{}` does not satisfy constraint `{c}`", p.as_str()),
                                span,
                            ));
                        }
                    }
                    Type::Func(_, _) => {
                        if !c.allows_func() {
                            let resolved = self.resolve_deep(&other);
                            return Err(CompileError::new(
                                "type",
                                format!("function type `{resolved}` does not satisfy constraint `{c}`"),
                                span,
                            ));
                        }
                    }
                    Type::Var(_) => unreachable!(),
                }
                self.vars[v.0] = VarState::Bound(other);
                Ok(())
            }
            (Type::Func(ps1, r1), Type::Func(ps2, r2)) => {
                if ps1.len() != ps2.len() {
                    return Err(CompileError::new(
                        "type",
                        format!(
                            "function arity mismatch: expected {} argument(s), found {}",
                            ps1.len(),
                            ps2.len()
                        ),
                        span,
                    ));
                }
                for (p1, p2) in ps1.iter().zip(ps2.iter()) {
                    self.unify(p1, p2, span)?;
                }
                self.unify(&r1, &r2, span)
            }
            (t1, t2) => {
                let d1 = self.resolve_deep(&t1);
                let d2 = self.resolve_deep(&t2);
                Err(CompileError::new(
                    "type",
                    format!("type mismatch: expected `{d1}`, found `{d2}`"),
                    span,
                ))
            }
        }
    }

    fn lower_type_expr(&self, te: &TypeExpr) -> Type {
        match te {
            TypeExpr::Prim(p) => Type::Prim(*p),
            TypeExpr::Func(params, ret) => Type::Func(
                params.iter().map(|p| self.lower_type_expr(p)).collect(),
                Box::new(self.lower_type_expr(ret)),
            ),
        }
    }

    fn instantiate(&mut self, scheme: &Scheme) -> (Type, Vec<Type>) {
        let mut subst = HashMap::new();
        let mut type_args = Vec::with_capacity(scheme.quantified.len());
        for &(var, constraint) in &scheme.quantified {
            let fresh = self.fresh_ty(constraint);
            subst.insert(var, fresh.clone());
            type_args.push(fresh);
        }
        let ty = subst_type(&scheme.ty, &subst);
        (ty, type_args)
    }

    fn instantiate_builtin(&mut self, builtin: Builtin) -> (Type, Vec<Type>) {
        match builtin {
            Builtin::Add | Builtin::Sub | Builtin::Mul | Builtin::Div => {
                let a = self.fresh_ty(Constraint::NUM);
                let ty = Type::Func(vec![a.clone(), a.clone()], Box::new(a.clone()));
                (ty, vec![a])
            }
            Builtin::Neg => {
                let a = self.fresh_ty(Constraint::NUM);
                let ty = Type::Func(vec![a.clone()], Box::new(a.clone()));
                (ty, vec![a])
            }
            Builtin::Rem => {
                let a = self.fresh_ty(Constraint::INT);
                let ty = Type::Func(vec![a.clone(), a.clone()], Box::new(a.clone()));
                (ty, vec![a])
            }
            Builtin::Eq | Builtin::Ne => {
                let a = self.fresh_ty(Constraint::EQ);
                let ty = Type::Func(
                    vec![a.clone(), a.clone()],
                    Box::new(Type::Prim(PrimType::Bool)),
                );
                (ty, vec![a])
            }
            Builtin::Lt | Builtin::Le | Builtin::Gt | Builtin::Ge => {
                let a = self.fresh_ty(Constraint::ORD);
                let ty = Type::Func(
                    vec![a.clone(), a.clone()],
                    Box::new(Type::Prim(PrimType::Bool)),
                );
                (ty, vec![a])
            }
            Builtin::Not => (
                Type::Func(
                    vec![Type::Prim(PrimType::Bool)],
                    Box::new(Type::Prim(PrimType::Bool)),
                ),
                vec![],
            ),
            Builtin::PrintChar => (
                Type::Func(
                    vec![Type::Prim(PrimType::Char)],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                vec![],
            ),
            Builtin::PrintI64 => (
                Type::Func(
                    vec![Type::Prim(PrimType::I64)],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                vec![],
            ),
            Builtin::ClockNs => (
                Type::Func(vec![], Box::new(Type::Prim(PrimType::I64))),
                vec![],
            ),
            Builtin::Assert => (
                Type::Func(
                    vec![Type::Prim(PrimType::Bool)],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                vec![],
            ),
        }
    }

    fn check_program(&mut self, program: &Program) -> Result<TypedProgram, CompileError> {
        let mut defn_map: HashMap<String, &Defn> = HashMap::new();
        let mut defn_order = Vec::new();
        for defn in &program.defns {
            if Builtin::from_name(&defn.name).is_some() {
                return Err(CompileError::new(
                    "type",
                    format!("cannot redefine built-in `{}`", defn.name),
                    defn.span,
                ));
            }
            if defn_map.insert(defn.name.clone(), defn).is_some() {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate top-level definition `{}`", defn.name),
                    defn.span,
                ));
            }
            defn_order.push(defn.name.clone());
        }

        if !defn_map.contains_key("main") {
            return Err(CompileError::new(
                "type",
                "missing entrypoint `(defn main [] ...)`",
                Span::default(),
            ));
        }

        // Compute top-level dependency SCCs (callees before callers)
        let sccs = compute_sccs(&defn_order, &defn_map);
        let mut typed_defns: HashMap<String, TypedDefn> = HashMap::new();

        for scc in sccs {
            let scc_set: HashSet<String> = scc.iter().cloned().collect();

            // Step 1: allocate monomorphic signatures for every defn in this SCC
            let mut scc_sigs: HashMap<String, (Vec<(String, Type)>, Type, Type)> = HashMap::new();
            for name in &scc {
                let defn = defn_map[name];
                let mut seen_params = HashSet::new();
                let mut params = Vec::with_capacity(defn.params.len());
                let mut param_tys = Vec::with_capacity(defn.params.len());
                for p in &defn.params {
                    if !seen_params.insert(p.name.clone()) {
                        return Err(CompileError::new(
                            "type",
                            format!("duplicate parameter `{}` in `defn {}`", p.name, defn.name),
                            p.span,
                        ));
                    }
                    let ty = match &p.ty {
                        Some(te) => self.lower_type_expr(te),
                        None => self.fresh_ty(Constraint::Any),
                    };
                    param_tys.push(ty.clone());
                    params.push((p.name.clone(), ty));
                }
                let ret_ty = match &defn.ret_ty {
                    Some(te) => self.lower_type_expr(te),
                    None => self.fresh_ty(Constraint::Any),
                };
                let fn_ty = Type::Func(param_tys, Box::new(ret_ty.clone()));
                self.global_env.insert(
                    name.clone(),
                    EnvEntry::SameSccDefn {
                        name: name.clone(),
                        ty: fn_ty.clone(),
                    },
                );
                scc_sigs.insert(name.clone(), (params, ret_ty, fn_ty));
            }

            // Step 2: typecheck every defn body in the SCC
            let mut raw_bodies: HashMap<String, Vec<TypedExpr>> = HashMap::new();
            for name in &scc {
                let defn = defn_map[name];
                let (params, ret_ty, _) = scc_sigs[name].clone();
                let mut local_env = self.global_env.clone();
                for (pname, pty) in &params {
                    local_env.insert(pname.clone(), EnvEntry::Local(pty.clone()));
                }
                let (typed_body, body_ty) = self.check_body(&defn.body, &local_env)?;
                self.unify(&ret_ty, &body_ty, defn.span)?;
                raw_bodies.insert(name.clone(), typed_body);
            }

            // Step 3: generalize every defn in the SCC
            let mut scc_schemes: HashMap<String, Scheme> = HashMap::new();
            for name in &scc {
                let (_, _, fn_ty) = &scc_sigs[name];
                let resolved_fn_ty = self.resolve_deep(fn_ty);
                let mut fvs = Vec::new();
                collect_free_vars(&resolved_fn_ty, &mut fvs);
                let quantified = fvs
                    .into_iter()
                    .map(|id| (id, self.var_constraint(id)))
                    .collect();
                let scheme = Scheme {
                    quantified,
                    ty: resolved_fn_ty,
                };
                scc_schemes.insert(name.clone(), scheme.clone());
                self.global_env.insert(
                    name.clone(),
                    EnvEntry::PolyDefn {
                        name: name.clone(),
                        scheme,
                    },
                );
            }

            // Step 4: resolve types and patch intra-SCC DefnRef type_args
            for name in &scc {
                let defn = defn_map[name];
                let (params, ret_ty, _) = &scc_sigs[name];
                let resolved_params = params
                    .iter()
                    .map(|(n, t)| (n.clone(), self.resolve_deep(t)))
                    .collect();
                let resolved_ret = self.resolve_deep(ret_ty);
                let mut body = raw_bodies.remove(name).unwrap();
                for expr in &mut body {
                    self.finalize_expr(expr, &scc_set, &scc_schemes);
                }
                typed_defns.insert(
                    name.clone(),
                    TypedDefn {
                        name: name.clone(),
                        scheme: scc_schemes[name].clone(),
                        params: resolved_params,
                        ret_ty: resolved_ret,
                        body,
                        span: defn.span,
                    },
                );
            }
        }

        // Validate `main` signature is `() -> unit`
        let main_defn = &typed_defns["main"];
        let expected_main = Type::Func(vec![], Box::new(Type::Prim(PrimType::Unit)));
        if main_defn.scheme.ty != expected_main || !main_defn.scheme.quantified.is_empty() {
            return Err(CompileError::new(
                "type",
                format!(
                    "`main` must have type `(fn [] unit)`, found `{}`",
                    main_defn.scheme.ty
                ),
                main_defn.span,
            ));
        }

        // Snapshot constraints of all remaining unbound type vars
        let mut var_constraints = HashMap::new();
        for (idx, state) in self.vars.iter().enumerate() {
            if let VarState::Unbound(c) = state {
                var_constraints.insert(TypeVarId(idx), *c);
            }
        }

        Ok(TypedProgram {
            defns: typed_defns,
            defn_order,
            var_constraints,
        })
    }

    fn finalize_expr(
        &mut self,
        expr: &mut TypedExpr,
        scc_set: &HashSet<String>,
        scc_schemes: &HashMap<String, Scheme>,
    ) {
        expr.ty = self.resolve_deep(&expr.ty);
        match &mut expr.kind {
            TypedExprKind::IntLit(_)
            | TypedExprKind::FloatLit(_)
            | TypedExprKind::BoolLit(_)
            | TypedExprKind::CharLit(_)
            | TypedExprKind::NilLit
            | TypedExprKind::LocalVar(_) => {}
            TypedExprKind::DefnRef { name, type_args } => {
                if scc_set.contains(name) {
                    let scheme = &scc_schemes[name];
                    *type_args = scheme
                        .quantified
                        .iter()
                        .map(|(id, _)| Type::Var(*id))
                        .collect();
                } else {
                    for ta in type_args.iter_mut() {
                        *ta = self.resolve_deep(ta);
                    }
                }
            }
            TypedExprKind::BuiltinRef { type_args, .. } => {
                for ta in type_args.iter_mut() {
                    *ta = self.resolve_deep(ta);
                }
            }
            TypedExprKind::Let { bindings, body } => {
                for (_, ty, init) in bindings.iter_mut() {
                    *ty = self.resolve_deep(ty);
                    self.finalize_expr(init, scc_set, scc_schemes);
                }
                for e in body.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
            TypedExprKind::Fn {
                params,
                ret_ty,
                body,
            } => {
                for (_, ty) in params.iter_mut() {
                    *ty = self.resolve_deep(ty);
                }
                *ret_ty = self.resolve_deep(ret_ty);
                for e in body.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
            TypedExprKind::If {
                cond,
                then_br,
                else_br,
            } => {
                self.finalize_expr(cond, scc_set, scc_schemes);
                self.finalize_expr(then_br, scc_set, scc_schemes);
                self.finalize_expr(else_br, scc_set, scc_schemes);
            }
            TypedExprKind::Do(exprs) => {
                for e in exprs.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
            TypedExprKind::Call { callee, args } => {
                self.finalize_expr(callee, scc_set, scc_schemes);
                for a in args.iter_mut() {
                    self.finalize_expr(a, scc_set, scc_schemes);
                }
            }
        }
    }

    fn check_body(
        &mut self,
        body: &[Spanned<Expr>],
        env: &HashMap<String, EnvEntry>,
    ) -> Result<(Vec<TypedExpr>, Type), CompileError> {
        let mut typed = Vec::with_capacity(body.len());
        let mut last_ty = Type::Prim(PrimType::Unit);
        for expr in body {
            let te = self.check_expr(expr, env)?;
            last_ty = te.ty.clone();
            typed.push(te);
        }
        Ok((typed, last_ty))
    }

    fn check_expr(
        &mut self,
        expr: &Spanned<Expr>,
        env: &HashMap<String, EnvEntry>,
    ) -> Result<TypedExpr, CompileError> {
        let span = expr.span;
        match &expr.node {
            Expr::IntLit(v, width) => {
                let ty = match width {
                    Some(IntWidth::I32) => Type::Prim(PrimType::I32),
                    Some(IntWidth::I64) => Type::Prim(PrimType::I64),
                    None => self.fresh_ty(Constraint::INT),
                };
                Ok(TypedExpr {
                    kind: TypedExprKind::IntLit(*v),
                    ty,
                    span,
                })
            }
            Expr::FloatLit(v, width) => {
                let ty = match width {
                    Some(FloatWidth::F32) => Type::Prim(PrimType::F32),
                    Some(FloatWidth::F64) => Type::Prim(PrimType::F64),
                    None => self.fresh_ty(Constraint::FLOAT),
                };
                Ok(TypedExpr {
                    kind: TypedExprKind::FloatLit(*v),
                    ty,
                    span,
                })
            }
            Expr::BoolLit(b) => Ok(TypedExpr {
                kind: TypedExprKind::BoolLit(*b),
                ty: Type::Prim(PrimType::Bool),
                span,
            }),
            Expr::CharLit(c) => Ok(TypedExpr {
                kind: TypedExprKind::CharLit(*c),
                ty: Type::Prim(PrimType::Char),
                span,
            }),
            Expr::NilLit => Ok(TypedExpr {
                kind: TypedExprKind::NilLit,
                ty: Type::Prim(PrimType::Unit),
                span,
            }),
            Expr::Var(name) => self.check_var(name, span, env),
            Expr::Let { bindings, body } => {
                let mut inner_env = env.clone();
                let mut typed_bindings = Vec::with_capacity(bindings.len());
                for b in bindings {
                    let val = self.check_expr(&b.value, &inner_env)?;
                    let bind_ty = if let Some(ann) = &b.ty {
                        let expected = self.lower_type_expr(ann);
                        self.unify(&expected, &val.ty, b.span)?;
                        expected
                    } else {
                        val.ty.clone()
                    };
                    inner_env.insert(b.name.clone(), EnvEntry::Local(bind_ty.clone()));
                    typed_bindings.push((b.name.clone(), bind_ty, val));
                }
                let (typed_body, last_ty) = self.check_body(body, &inner_env)?;
                Ok(TypedExpr {
                    kind: TypedExprKind::Let {
                        bindings: typed_bindings,
                        body: typed_body,
                    },
                    ty: last_ty,
                    span,
                })
            }
            Expr::Fn {
                params,
                ret_ty,
                body,
            } => {
                let mut inner_env = env.clone();
                let mut seen = HashSet::new();
                let mut typed_params = Vec::with_capacity(params.len());
                let mut param_tys = Vec::with_capacity(params.len());
                for p in params {
                    if !seen.insert(p.name.clone()) {
                        return Err(CompileError::new(
                            "type",
                            format!("duplicate parameter `{}` in `fn`", p.name),
                            p.span,
                        ));
                    }
                    let ty = match &p.ty {
                        Some(te) => self.lower_type_expr(te),
                        None => self.fresh_ty(Constraint::Any),
                    };
                    inner_env.insert(p.name.clone(), EnvEntry::Local(ty.clone()));
                    param_tys.push(ty.clone());
                    typed_params.push((p.name.clone(), ty));
                }
                let (typed_body, body_ty) = self.check_body(body, &inner_env)?;
                let final_ret = if let Some(ann) = ret_ty {
                    let expected = self.lower_type_expr(ann);
                    self.unify(&expected, &body_ty, span)?;
                    expected
                } else {
                    body_ty
                };
                let fn_ty = Type::Func(param_tys, Box::new(final_ret.clone()));
                Ok(TypedExpr {
                    kind: TypedExprKind::Fn {
                        params: typed_params,
                        ret_ty: final_ret,
                        body: typed_body,
                    },
                    ty: fn_ty,
                    span,
                })
            }
            Expr::If {
                cond,
                then_br,
                else_br,
            } => {
                let tcond = self.check_expr(cond, env)?;
                self.unify(&Type::Prim(PrimType::Bool), &tcond.ty, cond.span)?;
                let tthen = self.check_expr(then_br, env)?;
                let telse = self.check_expr(else_br, env)?;
                self.unify(&tthen.ty, &telse.ty, span)?;
                let ty = tthen.ty.clone();
                Ok(TypedExpr {
                    kind: TypedExprKind::If {
                        cond: Box::new(tcond),
                        then_br: Box::new(tthen),
                        else_br: Box::new(telse),
                    },
                    ty,
                    span,
                })
            }
            Expr::Do(exprs) => {
                let (typed_exprs, last_ty) = self.check_body(exprs, env)?;
                Ok(TypedExpr {
                    kind: TypedExprKind::Do(typed_exprs),
                    ty: last_ty,
                    span,
                })
            }
            Expr::As { ty, expr: inner } => {
                let expected = self.lower_type_expr(ty);
                let mut tinner = self.check_expr(inner, env)?;
                self.unify(&expected, &tinner.ty, span)?;
                tinner.ty = expected;
                Ok(tinner)
            }
            Expr::Call { callee, args } => {
                // Special case: unary negation `(- x)` when `-` is not shadowed locally
                let tcallee = if matches!(&callee.node, Expr::Var(s) if s == "-")
                    && args.len() == 1
                    && !env.contains_key("-")
                {
                    let (bty, type_args) = self.instantiate_builtin(Builtin::Neg);
                    TypedExpr {
                        kind: TypedExprKind::BuiltinRef {
                            builtin: Builtin::Neg,
                            type_args,
                        },
                        ty: bty,
                        span: callee.span,
                    }
                } else {
                    self.check_expr(callee, env)?
                };

                let mut targs = Vec::with_capacity(args.len());
                let mut arg_tys = Vec::with_capacity(args.len());
                for a in args {
                    let ta = self.check_expr(a, env)?;
                    arg_tys.push(ta.ty.clone());
                    targs.push(ta);
                }

                let ret_ty = self.fresh_ty(Constraint::Any);
                let expected_callee = Type::Func(arg_tys, Box::new(ret_ty.clone()));
                self.unify(&tcallee.ty, &expected_callee, span)?;

                Ok(TypedExpr {
                    kind: TypedExprKind::Call {
                        callee: Box::new(tcallee),
                        args: targs,
                    },
                    ty: ret_ty,
                    span,
                })
            }
        }
    }

    fn check_var(
        &mut self,
        name: &str,
        span: Span,
        env: &HashMap<String, EnvEntry>,
    ) -> Result<TypedExpr, CompileError> {
        if let Some(entry) = env.get(name) {
            match entry {
                EnvEntry::Local(ty) => Ok(TypedExpr {
                    kind: TypedExprKind::LocalVar(name.to_string()),
                    ty: ty.clone(),
                    span,
                }),
                EnvEntry::SameSccDefn { name, ty } => Ok(TypedExpr {
                    kind: TypedExprKind::DefnRef {
                        name: name.clone(),
                        type_args: vec![],
                    },
                    ty: ty.clone(),
                    span,
                }),
                EnvEntry::PolyDefn { name, scheme } => {
                    let (ty, type_args) = self.instantiate(scheme);
                    Ok(TypedExpr {
                        kind: TypedExprKind::DefnRef {
                            name: name.clone(),
                            type_args,
                        },
                        ty,
                        span,
                    })
                }
            }
        } else if let Some(builtin) = Builtin::from_name(name) {
            let (ty, type_args) = self.instantiate_builtin(builtin);
            Ok(TypedExpr {
                kind: TypedExprKind::BuiltinRef { builtin, type_args },
                ty,
                span,
            })
        } else {
            Err(CompileError::new(
                "type",
                format!("unbound identifier `{name}`"),
                span,
            ))
        }
    }
}

fn subst_type(ty: &Type, subst: &HashMap<TypeVarId, Type>) -> Type {
    match ty {
        Type::Prim(p) => Type::Prim(*p),
        Type::Var(id) => subst.get(id).cloned().unwrap_or(Type::Var(*id)),
        Type::Func(params, ret) => Type::Func(
            params.iter().map(|p| subst_type(p, subst)).collect(),
            Box::new(subst_type(ret, subst)),
        ),
    }
}

fn collect_free_vars(ty: &Type, out: &mut Vec<TypeVarId>) {
    match ty {
        Type::Prim(_) => {}
        Type::Var(id) => {
            if !out.contains(id) {
                out.push(*id);
            }
        }
        Type::Func(params, ret) => {
            for p in params {
                collect_free_vars(p, out);
            }
            collect_free_vars(ret, out);
        }
    }
}

/// Tarjan's SCC algorithm over top-level `defn` references, returning SCCs in
/// dependency order (callees before callers).
fn compute_sccs(defn_order: &[String], defn_map: &HashMap<String, &Defn>) -> Vec<Vec<String>> {
    let mut deps: HashMap<String, Vec<String>> = HashMap::new();
    for name in defn_order {
        let defn = defn_map[name];
        let mut bound: HashSet<String> = defn.params.iter().map(|p| p.name.clone()).collect();
        let mut referenced = Vec::new();
        for e in &defn.body {
            collect_expr_refs(&e.node, &mut bound, defn_map, &mut referenced);
        }
        deps.insert(name.clone(), referenced);
    }

    struct Tarjan<'a> {
        deps: &'a HashMap<String, Vec<String>>,
        index: usize,
        indices: HashMap<String, usize>,
        lowlink: HashMap<String, usize>,
        stack: Vec<String>,
        on_stack: HashSet<String>,
        sccs: Vec<Vec<String>>,
    }

    impl<'a> Tarjan<'a> {
        fn strongconnect(&mut self, v: String) {
            self.indices.insert(v.clone(), self.index);
            self.lowlink.insert(v.clone(), self.index);
            self.index += 1;
            self.stack.push(v.clone());
            self.on_stack.insert(v.clone());

            if let Some(neighbors) = self.deps.get(&v) {
                for w in neighbors {
                    if !self.indices.contains_key(w) {
                        self.strongconnect(w.clone());
                        let low = self.lowlink[&v].min(self.lowlink[w]);
                        self.lowlink.insert(v.clone(), low);
                    } else if self.on_stack.contains(w) {
                        let low = self.lowlink[&v].min(self.indices[w]);
                        self.lowlink.insert(v.clone(), low);
                    }
                }
            }

            if self.lowlink[&v] == self.indices[&v] {
                let mut scc = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack.remove(&w);
                    let done = w == v;
                    scc.push(w);
                    if done {
                        break;
                    }
                }
                self.sccs.push(scc);
            }
        }
    }

    let mut tarjan = Tarjan {
        deps: &deps,
        index: 0,
        indices: HashMap::new(),
        lowlink: HashMap::new(),
        stack: Vec::new(),
        on_stack: HashSet::new(),
        sccs: Vec::new(),
    };

    for name in defn_order {
        if !tarjan.indices.contains_key(name) {
            tarjan.strongconnect(name.clone());
        }
    }

    tarjan.sccs
}

fn collect_expr_refs(
    expr: &Expr,
    bound: &mut HashSet<String>,
    defn_map: &HashMap<String, &Defn>,
    out: &mut Vec<String>,
) {
    match expr {
        Expr::IntLit(_, _)
        | Expr::FloatLit(_, _)
        | Expr::BoolLit(_)
        | Expr::CharLit(_)
        | Expr::NilLit => {}
        Expr::Var(name) => {
            if !bound.contains(name) && defn_map.contains_key(name) && !out.contains(name) {
                out.push(name.clone());
            }
        }
        Expr::Let { bindings, body } => {
            let mut local_bound = bound.clone();
            for b in bindings {
                collect_expr_refs(&b.value.node, &mut local_bound, defn_map, out);
                local_bound.insert(b.name.clone());
            }
            for e in body {
                collect_expr_refs(&e.node, &mut local_bound, defn_map, out);
            }
        }
        Expr::Fn { params, body, .. } => {
            let mut local_bound = bound.clone();
            for p in params {
                local_bound.insert(p.name.clone());
            }
            for e in body {
                collect_expr_refs(&e.node, &mut local_bound, defn_map, out);
            }
        }
        Expr::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_expr_refs(&cond.node, bound, defn_map, out);
            collect_expr_refs(&then_br.node, bound, defn_map, out);
            collect_expr_refs(&else_br.node, bound, defn_map, out);
        }
        Expr::Do(exprs) => {
            for e in exprs {
                collect_expr_refs(&e.node, bound, defn_map, out);
            }
        }
        Expr::As { expr, .. } => collect_expr_refs(&expr.node, bound, defn_map, out),
        Expr::Call { callee, args } => {
            collect_expr_refs(&callee.node, bound, defn_map, out);
            for a in args {
                collect_expr_refs(&a.node, bound, defn_map, out);
            }
        }
    }
}
