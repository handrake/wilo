mod builtin;
mod infer;
mod pattern;
mod scc;
mod uniqueness;

pub use builtin::Builtin;

use std::collections::HashMap;

use crate::ast::{PrimType, Program, TypeExpr};
use crate::span::{CompileError, Span};
use crate::types::{Constraint, FuncQuals, Qualifier, Scheme, Type, TypeVarId};

#[derive(Debug, Clone)]
pub struct TypedRecordDef {
    pub name: String,
    pub type_params: Vec<TypeVarId>,
    pub fields: Vec<(String, Type)>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypedVariantDef {
    pub name: String,
    pub fields: Vec<Type>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypedAdtDef {
    pub name: String,
    pub type_params: Vec<TypeVarId>,
    pub variants: Vec<TypedVariantDef>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypedProgram {
    pub records: HashMap<String, TypedRecordDef>,
    pub adts: HashMap<String, TypedAdtDef>,
    pub defns: HashMap<String, TypedDefn>,
    pub defn_order: Vec<String>,
    pub var_constraints: HashMap<TypeVarId, Constraint>,
}

#[derive(Debug, Clone)]
pub struct TypedDefn {
    pub name: String,
    pub scheme: Scheme,
    pub params: Vec<(String, Type)>,
    pub param_quals: Vec<Qualifier>,
    pub param_func_quals: Vec<Option<FuncQuals>>,
    pub ret_ty: Type,
    pub ret_qual: Qualifier,
    pub ret_func_quals: Option<FuncQuals>,
    pub body: Vec<TypedExpr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypedPattern {
    pub kind: TypedPatternKind,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum TypedPatternKind {
    Wildcard,
    Var(String),
    IntLit(i128),
    FloatLit(f64),
    BoolLit(bool),
    CharLit(char),
    StrLit(String),
    NilLit,
    Tuple(Vec<TypedPattern>),
    Record {
        record_name: String,
        type_args: Vec<Type>,
        args: Vec<TypedPattern>,
    },
    Variant {
        adt_name: String,
        variant_idx: usize,
        type_args: Vec<Type>,
        args: Vec<TypedPattern>,
    },
}

#[derive(Debug, Clone)]
pub struct TypedMatchArm {
    pub pattern: TypedPattern,
    pub body: Vec<TypedExpr>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct TypedLetRecBinding {
    pub name: String,
    pub fn_ty: Type,
    pub params: Vec<(String, Type)>,
    pub param_quals: Vec<Qualifier>,
    pub param_func_quals: Vec<Option<FuncQuals>>,
    pub ret_ty: Type,
    pub ret_qual: Qualifier,
    pub ret_func_quals: Option<FuncQuals>,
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
    StrLit(String),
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
    RecordCtorRef {
        record_name: String,
        type_args: Vec<Type>,
    },
    VariantCtorRef {
        adt_name: String,
        variant_idx: usize,
        variant_name: String,
        type_args: Vec<Type>,
    },
    Tuple(Vec<TypedExpr>),
    Array(Vec<TypedExpr>),
    TupleGet {
        target: Box<TypedExpr>,
        index: usize,
    },
    RecordGet {
        target: Box<TypedExpr>,
        record_name: String,
        type_args: Vec<Type>,
        field_index: usize,
    },
    Match {
        scrutinee: Box<TypedExpr>,
        arms: Vec<TypedMatchArm>,
    },
    Let {
        bindings: Vec<(String, Type, TypedExpr)>,
        binding_quals: Vec<(Option<Qualifier>, Option<FuncQuals>)>,
        body: Vec<TypedExpr>,
    },
    LetRec {
        bindings: Vec<TypedLetRecBinding>,
        body: Vec<TypedExpr>,
    },
    Fn {
        params: Vec<(String, Type)>,
        param_quals: Vec<Qualifier>,
        param_func_quals: Vec<Option<FuncQuals>>,
        ret_ty: Type,
        ret_qual: Qualifier,
        ret_func_quals: Option<FuncQuals>,
        body: Vec<TypedExpr>,
    },
    If {
        cond: Box<TypedExpr>,
        then_br: Box<TypedExpr>,
        else_br: Box<TypedExpr>,
    },
    Do(Vec<TypedExpr>),
    Qualify {
        expr: Box<TypedExpr>,
        qual: Qualifier,
        func_quals: Option<FuncQuals>,
    },
    Call {
        callee: Box<TypedExpr>,
        args: Vec<TypedExpr>,
    },
}

#[derive(Clone)]
pub(super) enum VarState {
    Unbound(Constraint),
    Bound(Type),
}

#[derive(Clone)]
pub(super) enum CtorKind {
    Record {
        record_name: String,
    },
    Variant {
        adt_name: String,
        variant_idx: usize,
        variant_name: String,
    },
}

#[derive(Clone)]
pub(super) enum EnvEntry {
    SameSccDefn { name: String, ty: Type },
    PolyDefn { name: String, scheme: Scheme },
    Ctor { kind: CtorKind, scheme: Scheme },
}

pub fn typecheck(program: &Program) -> Result<TypedProgram, CompileError> {
    let mut checker = TypeChecker::new();
    let typed = checker.check_program(program)?;
    uniqueness::check_program(&typed)?;
    Ok(typed)
}

pub(super) struct TypeChecker {
    pub(super) vars: Vec<VarState>,
    pub(super) global_env: HashMap<String, EnvEntry>,
    pub(super) type_arities: HashMap<String, usize>,
    pub(super) records: HashMap<String, TypedRecordDef>,
    pub(super) adts: HashMap<String, TypedAdtDef>,
    pub(super) ctors: HashMap<String, (CtorKind, Scheme)>,
}

impl TypeChecker {
    pub(super) fn new() -> Self {
        Self {
            vars: Vec::new(),
            global_env: HashMap::new(),
            type_arities: HashMap::new(),
            records: HashMap::new(),
            adts: HashMap::new(),
            ctors: HashMap::new(),
        }
    }

    pub(super) fn fresh_var(&mut self, constraint: Constraint) -> TypeVarId {
        let id = TypeVarId(self.vars.len());
        self.vars.push(VarState::Unbound(constraint));
        id
    }

    pub(super) fn fresh_ty(&mut self, constraint: Constraint) -> Type {
        Type::Var(self.fresh_var(constraint))
    }

    pub(super) fn resolve_shallow(&mut self, ty: &Type) -> Type {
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

    pub(super) fn resolve_deep(&mut self, ty: &Type) -> Type {
        match self.resolve_shallow(ty) {
            Type::Prim(p) => Type::Prim(p),
            Type::Var(id) => Type::Var(id),
            Type::Func(params, ret) => {
                let ps = params.iter().map(|p| self.resolve_deep(p)).collect();
                let r = self.resolve_deep(&ret);
                Type::Func(ps, Box::new(r))
            }
            Type::Tuple(elems) => Type::Tuple(elems.iter().map(|e| self.resolve_deep(e)).collect()),
            Type::Array(elem) => Type::Array(Box::new(self.resolve_deep(&elem))),
            Type::Named(name, args) => {
                Type::Named(name, args.iter().map(|a| self.resolve_deep(a)).collect())
            }
        }
    }

    pub(super) fn var_constraint(&self, id: TypeVarId) -> Constraint {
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
            Type::Tuple(elems) => elems.iter().any(|e| self.occurs(needle, e)),
            Type::Array(elem) => self.occurs(needle, &elem),
            Type::Named(_, args) => args.iter().any(|a| self.occurs(needle, a)),
        }
    }

    pub(super) fn unify(&mut self, a: &Type, b: &Type, span: Span) -> Result<(), CompileError> {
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
                    Type::Func(_, _) | Type::Tuple(_) | Type::Array(_) | Type::Named(_, _) => {
                        if !c.allows_non_prim() {
                            let resolved = self.resolve_deep(&other);
                            return Err(CompileError::new(
                                "type",
                                format!("type `{resolved}` does not satisfy constraint `{c}`"),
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
            (Type::Tuple(e1), Type::Tuple(e2)) => {
                if e1.len() != e2.len() {
                    return Err(CompileError::new(
                        "type",
                        format!(
                            "tuple arity mismatch: expected {} element(s), found {}",
                            e1.len(),
                            e2.len()
                        ),
                        span,
                    ));
                }
                for (a, b) in e1.iter().zip(e2.iter()) {
                    self.unify(a, b, span)?;
                }
                Ok(())
            }
            (Type::Array(e1), Type::Array(e2)) => self.unify(&e1, &e2, span),
            (Type::Named(n1, a1), Type::Named(n2, a2)) if n1 == n2 && a1.len() == a2.len() => {
                for (x, y) in a1.iter().zip(a2.iter()) {
                    self.unify(x, y, span)?;
                }
                Ok(())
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

    pub(super) fn lower_type_expr(
        &self,
        te: &TypeExpr,
        type_params: &HashMap<String, TypeVarId>,
    ) -> Result<Type, CompileError> {
        let (ty, _, _) = self.lower_type_expr_qualified(te, type_params, false, false)?;
        Ok(ty)
    }

    pub(super) fn lower_type_expr_qualified(
        &self,
        te: &TypeExpr,
        type_params: &HashMap<String, TypeVarId>,
        allow_read: bool,
        allow_uniq: bool,
    ) -> Result<(Type, Qualifier, Option<FuncQuals>), CompileError> {
        match te {
            TypeExpr::Uniq(inner, span) => {
                if !allow_uniq {
                    return Err(CompileError::new(
                        "uniqueness",
                        "`(uniq ...)` qualifier is not allowed in this position",
                        *span,
                    ));
                }
                let (inner_ty, inner_q, _) =
                    self.lower_type_expr_qualified(inner, type_params, false, false)?;
                if inner_q != Qualifier::Shared || !is_uniqueable_type(&inner_ty) {
                    return Err(CompileError::new(
                        "uniqueness",
                        format!(
                            "`(uniq ...)` only applies to `(array T)` or `bytes`, found `{inner_ty}`"
                        ),
                        *span,
                    ));
                }
                Ok((inner_ty, Qualifier::Uniq, None))
            }
            TypeExpr::Read(inner, span) => {
                if !allow_read {
                    return Err(CompileError::new(
                        "uniqueness",
                        "`(read ...)` borrow qualifier is only allowed on function parameters",
                        *span,
                    ));
                }
                let (inner_ty, inner_q, _) =
                    self.lower_type_expr_qualified(inner, type_params, false, false)?;
                if inner_q != Qualifier::Shared || !is_uniqueable_type(&inner_ty) {
                    return Err(CompileError::new(
                        "uniqueness",
                        format!(
                            "`(read ...)` only applies to `(array T)` or `bytes`, found `{inner_ty}`"
                        ),
                        *span,
                    ));
                }
                Ok((inner_ty, Qualifier::Read, None))
            }
            TypeExpr::Prim(p) => Ok((Type::Prim(*p), Qualifier::Shared, None)),
            TypeExpr::Func(params, ret) => {
                let mut ps = Vec::with_capacity(params.len());
                let mut p_quals = Vec::with_capacity(params.len());
                for p in params {
                    let (pty, pq, _) =
                        self.lower_type_expr_qualified(p, type_params, true, true)?;
                    ps.push(pty);
                    p_quals.push(pq);
                }
                let (r, rq, _) = self.lower_type_expr_qualified(ret, type_params, false, true)?;
                Ok((
                    Type::Func(ps, Box::new(r)),
                    Qualifier::Shared,
                    Some(FuncQuals {
                        params: p_quals,
                        ret: rq,
                    }),
                ))
            }
            TypeExpr::Tuple(elems) => {
                let mut es = Vec::with_capacity(elems.len());
                for e in elems {
                    let (ety, _, _) =
                        self.lower_type_expr_qualified(e, type_params, false, false)?;
                    es.push(ety);
                }
                Ok((Type::Tuple(es), Qualifier::Shared, None))
            }
            TypeExpr::Array(elem) => {
                let (ety, _, _) =
                    self.lower_type_expr_qualified(elem, type_params, false, false)?;
                Ok((Type::Array(Box::new(ety)), Qualifier::Shared, None))
            }
            TypeExpr::Named(name, args, span) => {
                if let Some(&tv) = type_params.get(name) {
                    if !args.is_empty() {
                        return Err(CompileError::new(
                            "type",
                            format!("type parameter `{name}` cannot take type arguments"),
                            *span,
                        ));
                    }
                    return Ok((Type::Var(tv), Qualifier::Shared, None));
                }
                let Some(&arity) = self.type_arities.get(name) else {
                    return Err(CompileError::new(
                        "type",
                        format!("unknown type `{name}`"),
                        *span,
                    ));
                };
                if args.len() != arity {
                    return Err(CompileError::new(
                        "type",
                        format!(
                            "type `{name}` expects {arity} type argument(s), found {}",
                            args.len()
                        ),
                        *span,
                    ));
                }
                let mut lowered_args = Vec::with_capacity(args.len());
                for a in args {
                    let (aty, _, _) =
                        self.lower_type_expr_qualified(a, type_params, false, false)?;
                    lowered_args.push(aty);
                }
                Ok((
                    Type::Named(name.clone(), lowered_args),
                    Qualifier::Shared,
                    None,
                ))
            }
        }
    }

    pub(super) fn instantiate(&mut self, scheme: &Scheme) -> (Type, Vec<Type>) {
        instantiate_scheme(&mut self.vars, scheme)
    }
}

fn is_uniqueable_type(ty: &Type) -> bool {
    matches!(ty, Type::Array(_) | Type::Prim(PrimType::Bytes))
}

pub(super) fn instantiate_scheme(vars: &mut Vec<VarState>, scheme: &Scheme) -> (Type, Vec<Type>) {
    let mut subst = HashMap::new();
    let mut type_args = Vec::with_capacity(scheme.quantified.len());
    for &(var, constraint) in &scheme.quantified {
        let id = TypeVarId(vars.len());
        vars.push(VarState::Unbound(constraint));
        let fresh = Type::Var(id);
        subst.insert(var, fresh.clone());
        type_args.push(fresh);
    }
    let ty = subst_type(&scheme.ty, &subst);
    (ty, type_args)
}

pub(super) fn subst_type(ty: &Type, subst: &HashMap<TypeVarId, Type>) -> Type {
    match ty {
        Type::Prim(p) => Type::Prim(*p),
        Type::Var(id) => subst.get(id).cloned().unwrap_or(Type::Var(*id)),
        Type::Func(params, ret) => Type::Func(
            params.iter().map(|p| subst_type(p, subst)).collect(),
            Box::new(subst_type(ret, subst)),
        ),
        Type::Tuple(elems) => Type::Tuple(elems.iter().map(|e| subst_type(e, subst)).collect()),
        Type::Array(elem) => Type::Array(Box::new(subst_type(elem, subst))),
        Type::Named(name, args) => Type::Named(
            name.clone(),
            args.iter().map(|a| subst_type(a, subst)).collect(),
        ),
    }
}

pub(super) fn collect_free_vars(ty: &Type, out: &mut Vec<TypeVarId>) {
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
        Type::Tuple(elems) => {
            for e in elems {
                collect_free_vars(e, out);
            }
        }
        Type::Array(elem) => collect_free_vars(elem, out),
        Type::Named(_, args) => {
            for a in args {
                collect_free_vars(a, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::scc::compute_sccs;
    use super::*;
    use crate::ast::Defn;
    use crate::parser::parse;

    fn check(src: &str) -> Result<TypedProgram, CompileError> {
        let prog = parse(src).expect("parse should succeed");
        typecheck(&prog)
    }

    #[test]
    fn constrained_generalization_preserves_exact_constraints() {
        let typed = check(
            r#"
            (defn add [x y] (+ x y))
            (defn inc [x] (+ x 1))
            (defn lt-fn [x y] (< x y))
            (defn same [x y] (= x y))
            (defn main [] nil)
            "#,
        )
        .expect("typecheck");

        assert_eq!(typed.defns["add"].scheme.quantified.len(), 1);
        assert_eq!(typed.defns["add"].scheme.quantified[0].1, Constraint::NUM);

        assert_eq!(typed.defns["inc"].scheme.quantified.len(), 1);
        assert_eq!(typed.defns["inc"].scheme.quantified[0].1, Constraint::INT);

        assert_eq!(typed.defns["lt-fn"].scheme.quantified.len(), 1);
        assert_eq!(typed.defns["lt-fn"].scheme.quantified[0].1, Constraint::ORD);

        assert_eq!(typed.defns["same"].scheme.quantified.len(), 1);
        assert_eq!(typed.defns["same"].scheme.quantified[0].1, Constraint::EQ);
    }

    #[test]
    fn local_shadowing_overrides_unary_minus_builtin() {
        let typed = check(
            r#"
            (defn main []
              (let [- (fn [x] (= x \a))]
                (if (- \a) nil nil)))
            "#,
        )
        .expect("shadowed `-` should accept char, not Num");

        // Verify the call callee inside the `let` body resolved to LocalVar("-")
        let TypedExprKind::Let { body, .. } = &typed.defns["main"].body[0].kind else {
            panic!("expected let");
        };
        let TypedExprKind::If { cond, .. } = &body[0].kind else {
            panic!("expected if");
        };
        let TypedExprKind::Call { callee, .. } = &cond.kind else {
            panic!("expected call");
        };
        assert!(matches!(&callee.kind, TypedExprKind::LocalVar(s) if s == "-"));
    }

    #[test]
    fn scc_dependency_order_and_shadowing_isolation() {
        let prog = parse(
            r#"
            (defn main [] (a 1))
            (defn a [n] (if (= n 0) (leaf n) (b (- n 1))))
            (defn b [n] (if (= n 0) (leaf n) (a (- n 1))))
            (defn leaf [x]
              ;; Shadowing `main` locally must not create a false dependency edge
              (let [main (+ x 1)] main))
            "#,
        )
        .expect("parse");

        let defn_order: Vec<String> = prog.defns.iter().map(|d| d.name.clone()).collect();
        let defn_map: HashMap<String, &Defn> =
            prog.defns.iter().map(|d| (d.name.clone(), d)).collect();
        let sccs = compute_sccs(&defn_order, &defn_map);

        let pos = |name: &str| {
            sccs.iter()
                .position(|scc| scc.iter().any(|n| n == name))
                .expect("defn in scc")
        };

        assert!(pos("leaf") < pos("a"), "callees must precede callers");
        assert_eq!(pos("a"), pos("b"), "mutually recursive fns share one SCC");
        assert!(pos("a") < pos("main"), "a/b SCC must precede main");
        assert_eq!(sccs[pos("leaf")].len(), 1);
        assert_eq!(sccs[pos("main")].len(), 1);
    }

    #[test]
    fn exhaustiveness_bool_tuple_matrix_and_witness() {
        check(
            r#"
            (defn f [t]
              (match t
                [(tuple true true) 1]
                [(tuple true false) 2]
                [(tuple false _) 3]))
            (defn main [] nil)
            "#,
        )
        .expect("complete bool tuple matrix should pass");

        let err = check(
            r#"
            (defn f [t]
              (match t
                [(tuple true true) 1]
                [(tuple false _) 3]))
            (defn main [] nil)
            "#,
        )
        .unwrap_err();
        assert_eq!(err.stage, "type");
        assert!(
            err.message.contains("(tuple true false)"),
            "got: {}",
            err.message
        );
    }

    #[test]
    fn exhaustiveness_single_variant_and_recursive_adt_termination() {
        check(
            r#"
            (deftype Wrapper [a] (Wrap a))
            (defn unwrap [w]
              (match w
                [(Wrap x) x]))
            (defn main [] nil)
            "#,
        )
        .expect("single-variant ADT is exhaustive with one arm");

        let err = check(
            r#"
            (deftype List [a]
              (Nil)
              (Cons a (List a)))
            (defn bad [xs]
              (match xs
                [(Nil) 0]))
            (defn main [] nil)
            "#,
        )
        .unwrap_err();
        assert_eq!(err.stage, "type");
        assert!(err.message.contains("(Cons _ _)"), "got: {}", err.message);

        let err2 = check(
            r#"
            (deftype Option [a] (None) (Some a))
            (deftype List [a] (Nil) (Cons a (List a)))
            (defn bad2 [xs]
              (match xs
                [(Nil) 0]
                [(Cons (None) _) 1]
                [(Cons (Some true) _) 2]))
            (defn main [] nil)
            "#,
        )
        .unwrap_err();
        assert_eq!(err2.stage, "type");
        assert!(
            err2.message.contains("(Cons (Some false) _)"),
            "got: {}",
            err2.message
        );
    }

    #[test]
    fn occurs_check_rejects_infinite_type_inside_tuple() {
        let err = check(
            r#"
            (defn bad [f] (f (tuple f 1)))
            (defn main [] nil)
            "#,
        )
        .unwrap_err();
        assert_eq!(err.stage, "type");
        assert!(err.message.contains("infinite type"));
    }

    #[test]
    fn exhaustiveness_terminates_on_direct_and_mutually_recursive_records() {
        // Direct recursive record: wildcard, variable, and constructor patterns
        check(
            r#"
            (defrecord Loop [^Loop next])
            (defn check-wild [^Loop x] (match x [_ nil]))
            (defn check-var [^Loop x] (match x [y nil]))
            (defn check-ctor [^Loop x] (match x [(Loop _) nil]))
            (defn main [] nil)
            "#,
        )
        .expect("direct recursive record match must terminate cleanly");

        // Mutually recursive records + single-variant recursive ADT
        check(
            r#"
            (defrecord RecA [^RecB b])
            (defrecord RecB [^RecA a])
            (deftype Fix (In Fix))
            (defn check-a [^RecA x] (match x [_ nil]))
            (defn check-b [^RecB x] (match x [(RecB (RecA _)) nil]))
            (defn check-fix [^Fix f] (match f [(In _) nil]))
            (defn main [] nil)
            "#,
        )
        .expect("mutually recursive records and single-variant recursive ADT must terminate");

        // Multi-column tuple with recursive record: exhaustive when other column is complete
        check(
            r#"
            (defrecord Loop [^Loop next])
            (defn check-ok [^Loop x ^bool b]
              (match (tuple x b)
                [(tuple _ true) 1]
                [(tuple _ false) 2]))
            (defn main [] nil)
            "#,
        )
        .expect("complete multi-column match with recursive record must pass");

        // Multi-column tuple with recursive record: missing pattern in another column still caught
        let err = check(
            r#"
            (defrecord Loop [^Loop next])
            (defn check-missing [^Loop x ^bool b]
              (match (tuple x b)
                [(tuple _ true) 1]))
            (defn main [] nil)
            "#,
        )
        .unwrap_err();
        assert_eq!(err.stage, "type");
        assert!(
            err.message.contains("(tuple _ false)"),
            "expected missing `(tuple _ false)`, got: {}",
            err.message
        );
    }
}
