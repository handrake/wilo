use std::collections::{HashMap, HashSet};

use crate::ast::{
    Defn, Expr, FieldAccess, FloatWidth, IntWidth, Pattern, PrimType, Program, TypeExpr,
};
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
    StrLen,
    StrByteAt,
    StrConcat,
    StrSlice,
    PrintStr,
    Println,
    ArrayMake,
    ArrayInit,
    ArrayLen,
    ArrayGet,
    ArraySet,
    ArraySlice,
    ArrayConcat,
    ArrayPush,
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
            "str-len" => Some(Builtin::StrLen),
            "str-byte-at" => Some(Builtin::StrByteAt),
            "str-concat" => Some(Builtin::StrConcat),
            "str-slice" => Some(Builtin::StrSlice),
            "print-str" => Some(Builtin::PrintStr),
            "println" => Some(Builtin::Println),
            "array-make" => Some(Builtin::ArrayMake),
            "array-init" => Some(Builtin::ArrayInit),
            "array-len" => Some(Builtin::ArrayLen),
            "array-get" => Some(Builtin::ArrayGet),
            "array-set" => Some(Builtin::ArraySet),
            "array-slice" => Some(Builtin::ArraySlice),
            "array-concat" => Some(Builtin::ArrayConcat),
            "array-push" => Some(Builtin::ArrayPush),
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
            Builtin::StrLen => "str-len",
            Builtin::StrByteAt => "str-byte-at",
            Builtin::StrConcat => "str-concat",
            Builtin::StrSlice => "str-slice",
            Builtin::PrintStr => "print-str",
            Builtin::Println => "println",
            Builtin::ArrayMake => "array-make",
            Builtin::ArrayInit => "array-init",
            Builtin::ArrayLen => "array-len",
            Builtin::ArrayGet => "array-get",
            Builtin::ArraySet => "array-set",
            Builtin::ArraySlice => "array-slice",
            Builtin::ArrayConcat => "array-concat",
            Builtin::ArrayPush => "array-push",
        }
    }
}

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
    pub ret_ty: Type,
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
        body: Vec<TypedExpr>,
    },
    LetRec {
        bindings: Vec<TypedLetRecBinding>,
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
enum CtorKind {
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
enum EnvEntry {
    Local(Type),
    SameSccDefn { name: String, ty: Type },
    PolyDefn { name: String, scheme: Scheme },
    Ctor { kind: CtorKind, scheme: Scheme },
}

pub fn typecheck(program: &Program) -> Result<TypedProgram, CompileError> {
    let mut checker = TypeChecker::new();
    checker.check_program(program)
}

struct TypeChecker {
    vars: Vec<VarState>,
    global_env: HashMap<String, EnvEntry>,
    type_arities: HashMap<String, usize>,
    records: HashMap<String, TypedRecordDef>,
    adts: HashMap<String, TypedAdtDef>,
    ctors: HashMap<String, (CtorKind, Scheme)>,
}

impl TypeChecker {
    fn new() -> Self {
        Self {
            vars: Vec::new(),
            global_env: HashMap::new(),
            type_arities: HashMap::new(),
            records: HashMap::new(),
            adts: HashMap::new(),
            ctors: HashMap::new(),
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
            Type::Tuple(elems) => Type::Tuple(elems.iter().map(|e| self.resolve_deep(e)).collect()),
            Type::Array(elem) => Type::Array(Box::new(self.resolve_deep(&elem))),
            Type::Named(name, args) => {
                Type::Named(name, args.iter().map(|a| self.resolve_deep(a)).collect())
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
            Type::Tuple(elems) => elems.iter().any(|e| self.occurs(needle, e)),
            Type::Array(elem) => self.occurs(needle, &elem),
            Type::Named(_, args) => args.iter().any(|a| self.occurs(needle, a)),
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

    fn lower_type_expr(
        &self,
        te: &TypeExpr,
        type_params: &HashMap<String, TypeVarId>,
    ) -> Result<Type, CompileError> {
        match te {
            TypeExpr::Prim(p) => Ok(Type::Prim(*p)),
            TypeExpr::Func(params, ret) => {
                let mut ps = Vec::with_capacity(params.len());
                for p in params {
                    ps.push(self.lower_type_expr(p, type_params)?);
                }
                let r = self.lower_type_expr(ret, type_params)?;
                Ok(Type::Func(ps, Box::new(r)))
            }
            TypeExpr::Tuple(elems) => {
                let mut es = Vec::with_capacity(elems.len());
                for e in elems {
                    es.push(self.lower_type_expr(e, type_params)?);
                }
                Ok(Type::Tuple(es))
            }
            TypeExpr::Array(elem) => Ok(Type::Array(Box::new(
                self.lower_type_expr(elem, type_params)?,
            ))),
            TypeExpr::Named(name, args, span) => {
                if let Some(&tv) = type_params.get(name) {
                    if !args.is_empty() {
                        return Err(CompileError::new(
                            "type",
                            format!("type parameter `{name}` cannot take type arguments"),
                            *span,
                        ));
                    }
                    return Ok(Type::Var(tv));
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
                    lowered_args.push(self.lower_type_expr(a, type_params)?);
                }
                Ok(Type::Named(name.clone(), lowered_args))
            }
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
            Builtin::StrLen => (
                Type::Func(
                    vec![Type::Prim(PrimType::Str)],
                    Box::new(Type::Prim(PrimType::I64)),
                ),
                vec![],
            ),
            Builtin::StrByteAt => (
                Type::Func(
                    vec![Type::Prim(PrimType::Str), Type::Prim(PrimType::I64)],
                    Box::new(Type::Prim(PrimType::I32)),
                ),
                vec![],
            ),
            Builtin::StrConcat => (
                Type::Func(
                    vec![Type::Prim(PrimType::Str), Type::Prim(PrimType::Str)],
                    Box::new(Type::Prim(PrimType::Str)),
                ),
                vec![],
            ),
            Builtin::StrSlice => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::Str),
                        Type::Prim(PrimType::I64),
                        Type::Prim(PrimType::I64),
                    ],
                    Box::new(Type::Prim(PrimType::Str)),
                ),
                vec![],
            ),
            Builtin::PrintStr | Builtin::Println => (
                Type::Func(
                    vec![Type::Prim(PrimType::Str)],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                vec![],
            ),
            Builtin::ArrayMake => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(vec![Type::Prim(PrimType::I64), a.clone()], Box::new(arr_a));
                (ty, vec![a])
            }
            Builtin::ArrayInit => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let init_fn = Type::Func(vec![Type::Prim(PrimType::I64)], Box::new(a.clone()));
                let ty = Type::Func(vec![Type::Prim(PrimType::I64), init_fn], Box::new(arr_a));
                (ty, vec![a])
            }
            Builtin::ArrayLen => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(vec![arr_a], Box::new(Type::Prim(PrimType::I64)));
                (ty, vec![a])
            }
            Builtin::ArrayGet => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(vec![arr_a, Type::Prim(PrimType::I64)], Box::new(a.clone()));
                (ty, vec![a])
            }
            Builtin::ArraySet => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(
                    vec![arr_a.clone(), Type::Prim(PrimType::I64), a.clone()],
                    Box::new(arr_a),
                );
                (ty, vec![a])
            }
            Builtin::ArraySlice => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(
                    vec![
                        arr_a.clone(),
                        Type::Prim(PrimType::I64),
                        Type::Prim(PrimType::I64),
                    ],
                    Box::new(arr_a),
                );
                (ty, vec![a])
            }
            Builtin::ArrayConcat => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(vec![arr_a.clone(), arr_a.clone()], Box::new(arr_a));
                (ty, vec![a])
            }
            Builtin::ArrayPush => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(vec![arr_a.clone(), a.clone()], Box::new(arr_a));
                (ty, vec![a])
            }
        }
    }

    fn register_types(&mut self, program: &Program) -> Result<(), CompileError> {
        let reserved_types = [
            "i32", "i64", "f32", "f64", "bool", "char", "unit", "str", "fn", "tuple", "array",
        ];

        // Pass 1: register all nominal type names and their arities so mutually
        // recursive records/ADTs can reference one another.
        for rec in &program.records {
            if reserved_types.contains(&rec.name.as_str()) {
                return Err(CompileError::new(
                    "type",
                    format!("cannot redefine built-in type `{}`", rec.name),
                    rec.span,
                ));
            }
            if self
                .type_arities
                .insert(rec.name.clone(), rec.type_params.len())
                .is_some()
            {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate type definition `{}`", rec.name),
                    rec.span,
                ));
            }
        }
        for adt in &program.adts {
            if reserved_types.contains(&adt.name.as_str()) {
                return Err(CompileError::new(
                    "type",
                    format!("cannot redefine built-in type `{}`", adt.name),
                    adt.span,
                ));
            }
            if self
                .type_arities
                .insert(adt.name.clone(), adt.type_params.len())
                .is_some()
            {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate type definition `{}`", adt.name),
                    adt.span,
                ));
            }
        }

        // Pass 2: lower record field types and register record constructors.
        for rec in &program.records {
            if Builtin::from_name(&rec.name).is_some() {
                return Err(CompileError::new(
                    "type",
                    format!("record constructor `{}` collides with built-in", rec.name),
                    rec.span,
                ));
            }
            let (tp_ids, tp_map) = self.alloc_type_params(&rec.type_params, &rec.name)?;
            let mut seen_fields = HashSet::new();
            let mut fields = Vec::with_capacity(rec.fields.len());
            let mut field_tys = Vec::with_capacity(rec.fields.len());
            for f in &rec.fields {
                if !seen_fields.insert(f.name.clone()) {
                    return Err(CompileError::new(
                        "type",
                        format!("duplicate field `{}` in `defrecord {}`", f.name, rec.name),
                        f.span,
                    ));
                }
                let ty = self.lower_type_expr(&f.ty, &tp_map)?;
                field_tys.push(ty.clone());
                fields.push((f.name.clone(), ty));
            }

            let ret_ty = Type::Named(
                rec.name.clone(),
                tp_ids.iter().map(|&id| Type::Var(id)).collect(),
            );
            let scheme = Scheme {
                quantified: tp_ids.iter().map(|&id| (id, Constraint::Any)).collect(),
                ty: Type::Func(field_tys, Box::new(ret_ty)),
            };
            let ctor_kind = CtorKind::Record {
                record_name: rec.name.clone(),
            };
            if self
                .ctors
                .insert(rec.name.clone(), (ctor_kind.clone(), scheme.clone()))
                .is_some()
            {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate constructor `{}`", rec.name),
                    rec.span,
                ));
            }
            self.global_env.insert(
                rec.name.clone(),
                EnvEntry::Ctor {
                    kind: ctor_kind,
                    scheme,
                },
            );
            self.records.insert(
                rec.name.clone(),
                TypedRecordDef {
                    name: rec.name.clone(),
                    type_params: tp_ids,
                    fields,
                    span: rec.span,
                },
            );
        }

        // Pass 3: lower ADT variant types and register variant constructors.
        for adt in &program.adts {
            let (tp_ids, tp_map) = self.alloc_type_params(&adt.type_params, &adt.name)?;
            let ret_ty = Type::Named(
                adt.name.clone(),
                tp_ids.iter().map(|&id| Type::Var(id)).collect(),
            );
            let mut typed_variants = Vec::with_capacity(adt.variants.len());
            for (v_idx, v) in adt.variants.iter().enumerate() {
                if Builtin::from_name(&v.name).is_some() {
                    return Err(CompileError::new(
                        "type",
                        format!("variant constructor `{}` collides with built-in", v.name),
                        v.span,
                    ));
                }
                let mut vfield_tys = Vec::with_capacity(v.fields.len());
                for fte in &v.fields {
                    vfield_tys.push(self.lower_type_expr(fte, &tp_map)?);
                }
                let scheme = Scheme {
                    quantified: tp_ids.iter().map(|&id| (id, Constraint::Any)).collect(),
                    ty: Type::Func(vfield_tys.clone(), Box::new(ret_ty.clone())),
                };
                let ctor_kind = CtorKind::Variant {
                    adt_name: adt.name.clone(),
                    variant_idx: v_idx,
                    variant_name: v.name.clone(),
                };
                if self
                    .ctors
                    .insert(v.name.clone(), (ctor_kind.clone(), scheme.clone()))
                    .is_some()
                {
                    return Err(CompileError::new(
                        "type",
                        format!("duplicate constructor `{}`", v.name),
                        v.span,
                    ));
                }
                self.global_env.insert(
                    v.name.clone(),
                    EnvEntry::Ctor {
                        kind: ctor_kind,
                        scheme,
                    },
                );
                typed_variants.push(TypedVariantDef {
                    name: v.name.clone(),
                    fields: vfield_tys,
                    span: v.span,
                });
            }
            self.adts.insert(
                adt.name.clone(),
                TypedAdtDef {
                    name: adt.name.clone(),
                    type_params: tp_ids,
                    variants: typed_variants,
                    span: adt.span,
                },
            );
        }

        Ok(())
    }

    fn alloc_type_params(
        &mut self,
        params: &[(String, Span)],
        owner: &str,
    ) -> Result<(Vec<TypeVarId>, HashMap<String, TypeVarId>), CompileError> {
        let mut ids = Vec::with_capacity(params.len());
        let mut map = HashMap::new();
        for (name, span) in params {
            let id = self.fresh_var(Constraint::Any);
            if map.insert(name.clone(), id).is_some() {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate type parameter `{name}` in `{owner}`"),
                    *span,
                ));
            }
            ids.push(id);
        }
        Ok((ids, map))
    }

    fn check_program(&mut self, program: &Program) -> Result<TypedProgram, CompileError> {
        self.register_types(program)?;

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
            if self.ctors.contains_key(&defn.name) {
                return Err(CompileError::new(
                    "type",
                    format!("`defn {}` collides with data constructor", defn.name),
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

        let no_tp = HashMap::new();
        let sccs = compute_sccs(&defn_order, &defn_map);
        let mut typed_defns: HashMap<String, TypedDefn> = HashMap::new();

        for scc in sccs {
            let scc_set: HashSet<String> = scc.iter().cloned().collect();

            // Step 1: allocate monomorphic signatures for every defn in this SCC
            type SccSig = (Vec<(String, Type)>, Type, Type);
            let mut scc_sigs: HashMap<String, SccSig> = HashMap::new();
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
                        Some(te) => self.lower_type_expr(te, &no_tp)?,
                        None => self.fresh_ty(Constraint::Any),
                    };
                    param_tys.push(ty.clone());
                    params.push((p.name.clone(), ty));
                }
                let ret_ty = match &defn.ret_ty {
                    Some(te) => self.lower_type_expr(te, &no_tp)?,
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

        // Validate `main` signature is `(fn [] unit)`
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

        let mut var_constraints = HashMap::new();
        for (idx, state) in self.vars.iter().enumerate() {
            if let VarState::Unbound(c) = state {
                var_constraints.insert(TypeVarId(idx), *c);
            }
        }

        Ok(TypedProgram {
            records: self.records.clone(),
            adts: self.adts.clone(),
            defns: typed_defns,
            defn_order,
            var_constraints,
        })
    }

    fn finalize_pattern(&mut self, pat: &mut TypedPattern) {
        pat.ty = self.resolve_deep(&pat.ty);
        match &mut pat.kind {
            TypedPatternKind::Wildcard
            | TypedPatternKind::Var(_)
            | TypedPatternKind::IntLit(_)
            | TypedPatternKind::FloatLit(_)
            | TypedPatternKind::BoolLit(_)
            | TypedPatternKind::CharLit(_)
            | TypedPatternKind::StrLit(_)
            | TypedPatternKind::NilLit => {}
            TypedPatternKind::Tuple(sub) => {
                for p in sub.iter_mut() {
                    self.finalize_pattern(p);
                }
            }
            TypedPatternKind::Record {
                type_args, args, ..
            }
            | TypedPatternKind::Variant {
                type_args, args, ..
            } => {
                for ta in type_args.iter_mut() {
                    *ta = self.resolve_deep(ta);
                }
                for p in args.iter_mut() {
                    self.finalize_pattern(p);
                }
            }
        }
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
            | TypedExprKind::StrLit(_)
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
            TypedExprKind::BuiltinRef { type_args, .. }
            | TypedExprKind::RecordCtorRef { type_args, .. }
            | TypedExprKind::VariantCtorRef { type_args, .. } => {
                for ta in type_args.iter_mut() {
                    *ta = self.resolve_deep(ta);
                }
            }
            TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) => {
                for e in elems.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
            TypedExprKind::TupleGet { target, .. } => {
                self.finalize_expr(target, scc_set, scc_schemes);
            }
            TypedExprKind::RecordGet {
                target, type_args, ..
            } => {
                self.finalize_expr(target, scc_set, scc_schemes);
                for ta in type_args.iter_mut() {
                    *ta = self.resolve_deep(ta);
                }
            }
            TypedExprKind::Match { scrutinee, arms } => {
                self.finalize_expr(scrutinee, scc_set, scc_schemes);
                for arm in arms.iter_mut() {
                    self.finalize_pattern(&mut arm.pattern);
                    for e in arm.body.iter_mut() {
                        self.finalize_expr(e, scc_set, scc_schemes);
                    }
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
            TypedExprKind::LetRec { bindings, body } => {
                for b in bindings.iter_mut() {
                    b.fn_ty = self.resolve_deep(&b.fn_ty);
                    for (_, pty) in b.params.iter_mut() {
                        *pty = self.resolve_deep(pty);
                    }
                    b.ret_ty = self.resolve_deep(&b.ret_ty);
                    for e in b.body.iter_mut() {
                        self.finalize_expr(e, scc_set, scc_schemes);
                    }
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
        let no_tp = HashMap::new();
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
            Expr::StrLit(s) => Ok(TypedExpr {
                kind: TypedExprKind::StrLit(s.clone()),
                ty: Type::Prim(PrimType::Str),
                span,
            }),
            Expr::NilLit => Ok(TypedExpr {
                kind: TypedExprKind::NilLit,
                ty: Type::Prim(PrimType::Unit),
                span,
            }),
            Expr::Var(name) => self.check_var(name, span, env),
            Expr::Tuple(elems) => {
                let mut typed_elems = Vec::with_capacity(elems.len());
                let mut elem_tys = Vec::with_capacity(elems.len());
                for e in elems {
                    let te = self.check_expr(e, env)?;
                    elem_tys.push(te.ty.clone());
                    typed_elems.push(te);
                }
                Ok(TypedExpr {
                    kind: TypedExprKind::Tuple(typed_elems),
                    ty: Type::Tuple(elem_tys),
                    span,
                })
            }
            Expr::Array(elems) => {
                let elem_ty = self.fresh_ty(Constraint::Any);
                let mut typed_elems = Vec::with_capacity(elems.len());
                for e in elems {
                    let te = self.check_expr(e, env)?;
                    self.unify(&elem_ty, &te.ty, e.span)?;
                    typed_elems.push(te);
                }
                Ok(TypedExpr {
                    kind: TypedExprKind::Array(typed_elems),
                    ty: Type::Array(Box::new(elem_ty)),
                    span,
                })
            }
            Expr::FieldGet { target, field } => {
                let ttarget = self.check_expr(target, env)?;
                let target_ty = self.resolve_shallow(&ttarget.ty);
                match field {
                    FieldAccess::Index(idx, fspan) => match target_ty {
                        Type::Tuple(elems) => {
                            if *idx >= elems.len() {
                                return Err(CompileError::new(
                                    "type",
                                    format!(
                                        "tuple index {idx} out of bounds for tuple of arity {}",
                                        elems.len()
                                    ),
                                    *fspan,
                                ));
                            }
                            Ok(TypedExpr {
                                kind: TypedExprKind::TupleGet {
                                    target: Box::new(ttarget),
                                    index: *idx,
                                },
                                ty: elems[*idx].clone(),
                                span,
                            })
                        }
                        Type::Var(_) => Err(CompileError::new(
                            "type",
                            format!(
                                "cannot infer tuple arity for `(get ... {idx})`; add a type annotation or use `match`"
                            ),
                            span,
                        )),
                        other => {
                            let d = self.resolve_deep(&other);
                            Err(CompileError::new(
                                "type",
                                format!("cannot index non-tuple type `{d}`"),
                                span,
                            ))
                        }
                    },
                    FieldAccess::Name(fname, fspan) => {
                        let (rec_name, type_args) = match target_ty {
                            Type::Named(rname, targs) => {
                                if !self.records.contains_key(&rname) {
                                    return Err(CompileError::new(
                                        "type",
                                        format!(
                                            "`{rname}` is not a record; use `match` for ADT values"
                                        ),
                                        span,
                                    ));
                                }
                                (rname, targs)
                            }
                            Type::Var(_) => {
                                // Infer the record type if a unique record defines `fname`.
                                let mut matches: Vec<String> = self
                                    .records
                                    .values()
                                    .filter(|r| r.fields.iter().any(|(n, _)| n == fname))
                                    .map(|r| r.name.clone())
                                    .collect();
                                matches.sort();
                                match matches.len() {
                                    0 => {
                                        return Err(CompileError::new(
                                            "type",
                                            format!("no record defines field `{fname}`"),
                                            *fspan,
                                        ));
                                    }
                                    1 => {
                                        let rname = matches.pop().unwrap();
                                        let tp_len = self.records[&rname].type_params.len();
                                        let fresh_args: Vec<Type> = (0..tp_len)
                                            .map(|_| self.fresh_ty(Constraint::Any))
                                            .collect();
                                        let rec_ty = Type::Named(rname.clone(), fresh_args.clone());
                                        self.unify(&ttarget.ty, &rec_ty, target.span)?;
                                        (rname, fresh_args)
                                    }
                                    _ => {
                                        return Err(CompileError::new(
                                            "type",
                                            format!(
                                                "ambiguous record field `{fname}` (defined in {}); add a type annotation",
                                                matches.join(", ")
                                            ),
                                            *fspan,
                                        ));
                                    }
                                }
                            }
                            other => {
                                let d = self.resolve_deep(&other);
                                return Err(CompileError::new(
                                    "type",
                                    format!(
                                        "cannot access field `{fname}` on non-record type `{d}`"
                                    ),
                                    span,
                                ));
                            }
                        };

                        let rec_def = self.records[&rec_name].clone();
                        let Some((f_idx, (_, raw_fty))) = rec_def
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, (n, _))| n == fname)
                        else {
                            return Err(CompileError::new(
                                "type",
                                format!("record `{rec_name}` has no field `{fname}`"),
                                *fspan,
                            ));
                        };

                        let mut subst = HashMap::new();
                        for (&tv, arg) in rec_def.type_params.iter().zip(type_args.iter()) {
                            subst.insert(tv, arg.clone());
                        }
                        let field_ty = subst_type(raw_fty, &subst);
                        Ok(TypedExpr {
                            kind: TypedExprKind::RecordGet {
                                target: Box::new(ttarget),
                                record_name: rec_name,
                                type_args,
                                field_index: f_idx,
                            },
                            ty: field_ty,
                            span,
                        })
                    }
                }
            }
            Expr::Match { scrutinee, arms } => {
                let tscrut = self.check_expr(scrutinee, env)?;
                let result_ty = self.fresh_ty(Constraint::Any);
                let mut typed_arms = Vec::with_capacity(arms.len());

                for arm in arms {
                    let mut bindings: HashMap<String, Type> = HashMap::new();
                    let tpat = self.check_pattern(&arm.pattern, &tscrut.ty, &mut bindings)?;
                    let mut arm_env = env.clone();
                    for (bname, bty) in bindings {
                        arm_env.insert(bname, EnvEntry::Local(bty));
                    }
                    let (tbody, body_ty) = self.check_body(&arm.body, &arm_env)?;
                    self.unify(&result_ty, &body_ty, arm.span)?;
                    typed_arms.push(TypedMatchArm {
                        pattern: tpat,
                        body: tbody,
                        span: arm.span,
                    });
                }

                // Exhaustiveness check after all arm patterns have unified with scrutinee type
                let resolved_scrut = self.resolve_deep(&tscrut.ty);
                let matrix: Vec<Vec<TypedPattern>> =
                    typed_arms.iter().map(|a| vec![a.pattern.clone()]).collect();
                if let Some(witness) = self.find_missing_pattern(&[resolved_scrut], &matrix) {
                    return Err(CompileError::new(
                        "type",
                        format!(
                            "non-exhaustive `match`: pattern `{}` not covered",
                            witness[0]
                        ),
                        span,
                    ));
                }

                Ok(TypedExpr {
                    kind: TypedExprKind::Match {
                        scrutinee: Box::new(tscrut),
                        arms: typed_arms,
                    },
                    ty: result_ty,
                    span,
                })
            }
            Expr::Let { bindings, body } => {
                let mut inner_env = env.clone();
                let mut typed_bindings = Vec::with_capacity(bindings.len());
                for b in bindings {
                    let val = self.check_expr(&b.value, &inner_env)?;
                    let bind_ty = if let Some(ann) = &b.ty {
                        let expected = self.lower_type_expr(ann, &no_tp)?;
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
            Expr::LetRec { bindings, body } => {
                let mut inner_env = env.clone();
                let mut seen_names = HashSet::new();
                let mut binding_tys = Vec::with_capacity(bindings.len());
                for b in bindings {
                    if !seen_names.insert(b.name.clone()) {
                        return Err(CompileError::new(
                            "type",
                            format!("duplicate binding `{}` in `letrec`", b.name),
                            b.span,
                        ));
                    }
                    let ty = match &b.ty {
                        Some(ann) => self.lower_type_expr(ann, &no_tp)?,
                        None => self.fresh_ty(Constraint::Any),
                    };
                    inner_env.insert(b.name.clone(), EnvEntry::Local(ty.clone()));
                    binding_tys.push(ty);
                }

                let mut typed_bindings = Vec::with_capacity(bindings.len());
                for (b, expected_fn_ty) in bindings.iter().zip(binding_tys.into_iter()) {
                    let mut fn_env = inner_env.clone();
                    let mut seen_params = HashSet::new();
                    let mut typed_params = Vec::with_capacity(b.params.len());
                    let mut param_tys = Vec::with_capacity(b.params.len());
                    for p in &b.params {
                        if !seen_params.insert(p.name.clone()) {
                            return Err(CompileError::new(
                                "type",
                                format!(
                                    "duplicate parameter `{}` in `letrec` binding `{}`",
                                    p.name, b.name
                                ),
                                p.span,
                            ));
                        }
                        let pty = match &p.ty {
                            Some(te) => self.lower_type_expr(te, &no_tp)?,
                            None => self.fresh_ty(Constraint::Any),
                        };
                        fn_env.insert(p.name.clone(), EnvEntry::Local(pty.clone()));
                        param_tys.push(pty.clone());
                        typed_params.push((p.name.clone(), pty));
                    }
                    let (typed_fn_body, body_ty) = self.check_body(&b.body, &fn_env)?;
                    let final_ret = if let Some(ann) = &b.ret_ty {
                        let expected = self.lower_type_expr(ann, &no_tp)?;
                        self.unify(&expected, &body_ty, b.fn_span)?;
                        expected
                    } else {
                        body_ty
                    };
                    let inferred_fn_ty = Type::Func(param_tys, Box::new(final_ret.clone()));
                    self.unify(&expected_fn_ty, &inferred_fn_ty, b.span)?;
                    typed_bindings.push(TypedLetRecBinding {
                        name: b.name.clone(),
                        fn_ty: expected_fn_ty,
                        params: typed_params,
                        ret_ty: final_ret,
                        body: typed_fn_body,
                        span: b.span,
                    });
                }

                let (typed_body, last_ty) = self.check_body(body, &inner_env)?;
                Ok(TypedExpr {
                    kind: TypedExprKind::LetRec {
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
                        Some(te) => self.lower_type_expr(te, &no_tp)?,
                        None => self.fresh_ty(Constraint::Any),
                    };
                    inner_env.insert(p.name.clone(), EnvEntry::Local(ty.clone()));
                    param_tys.push(ty.clone());
                    typed_params.push((p.name.clone(), ty));
                }
                let (typed_body, body_ty) = self.check_body(body, &inner_env)?;
                let final_ret = if let Some(ann) = ret_ty {
                    let expected = self.lower_type_expr(ann, &no_tp)?;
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
                let expected = self.lower_type_expr(ty, &no_tp)?;
                let mut tinner = self.check_expr(inner, env)?;
                self.unify(&expected, &tinner.ty, span)?;
                tinner.ty = expected;
                Ok(tinner)
            }
            Expr::Call { callee, args } => {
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

    fn check_pattern(
        &mut self,
        pat: &Spanned<Pattern>,
        expected_ty: &Type,
        bindings: &mut HashMap<String, Type>,
    ) -> Result<TypedPattern, CompileError> {
        let span = pat.span;
        match &pat.node {
            Pattern::Wildcard => Ok(TypedPattern {
                kind: TypedPatternKind::Wildcard,
                ty: expected_ty.clone(),
                span,
            }),
            Pattern::Var(name) => {
                if bindings.contains_key(name) {
                    return Err(CompileError::new(
                        "type",
                        format!("duplicate pattern binding `{name}` in `match` arm"),
                        span,
                    ));
                }
                bindings.insert(name.clone(), expected_ty.clone());
                Ok(TypedPattern {
                    kind: TypedPatternKind::Var(name.clone()),
                    ty: expected_ty.clone(),
                    span,
                })
            }
            Pattern::IntLit(v, width) => {
                let lit_ty = match width {
                    Some(IntWidth::I32) => Type::Prim(PrimType::I32),
                    Some(IntWidth::I64) => Type::Prim(PrimType::I64),
                    None => self.fresh_ty(Constraint::INT),
                };
                self.unify(expected_ty, &lit_ty, span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::IntLit(*v),
                    ty: expected_ty.clone(),
                    span,
                })
            }
            Pattern::FloatLit(v, width) => {
                let lit_ty = match width {
                    Some(FloatWidth::F32) => Type::Prim(PrimType::F32),
                    Some(FloatWidth::F64) => Type::Prim(PrimType::F64),
                    None => self.fresh_ty(Constraint::FLOAT),
                };
                self.unify(expected_ty, &lit_ty, span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::FloatLit(*v),
                    ty: expected_ty.clone(),
                    span,
                })
            }
            Pattern::BoolLit(b) => {
                self.unify(expected_ty, &Type::Prim(PrimType::Bool), span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::BoolLit(*b),
                    ty: Type::Prim(PrimType::Bool),
                    span,
                })
            }
            Pattern::CharLit(c) => {
                self.unify(expected_ty, &Type::Prim(PrimType::Char), span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::CharLit(*c),
                    ty: Type::Prim(PrimType::Char),
                    span,
                })
            }
            Pattern::StrLit(s) => {
                self.unify(expected_ty, &Type::Prim(PrimType::Str), span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::StrLit(s.clone()),
                    ty: Type::Prim(PrimType::Str),
                    span,
                })
            }
            Pattern::NilLit => {
                self.unify(expected_ty, &Type::Prim(PrimType::Unit), span)?;
                Ok(TypedPattern {
                    kind: TypedPatternKind::NilLit,
                    ty: Type::Prim(PrimType::Unit),
                    span,
                })
            }
            Pattern::Tuple(subpats) => {
                let elem_tys: Vec<Type> = (0..subpats.len())
                    .map(|_| self.fresh_ty(Constraint::Any))
                    .collect();
                let tup_ty = Type::Tuple(elem_tys.clone());
                self.unify(expected_ty, &tup_ty, span)?;
                let mut typed_subs = Vec::with_capacity(subpats.len());
                for (sp, ety) in subpats.iter().zip(elem_tys.iter()) {
                    typed_subs.push(self.check_pattern(sp, ety, bindings)?);
                }
                Ok(TypedPattern {
                    kind: TypedPatternKind::Tuple(typed_subs),
                    ty: tup_ty,
                    span,
                })
            }
            Pattern::Ctor { name, args } => {
                let Some((ctor_kind, scheme)) = self.ctors.get(name).cloned() else {
                    return Err(CompileError::new(
                        "type",
                        format!("unknown constructor `{name}` in pattern"),
                        span,
                    ));
                };
                let (inst_ty, type_args) = self.instantiate(&scheme);
                let Type::Func(field_tys, ret_ty) = inst_ty else {
                    unreachable!("constructor scheme must be a function");
                };
                if args.len() != field_tys.len() {
                    return Err(CompileError::new(
                        "type",
                        format!(
                            "constructor `{name}` expects {} field(s), found {}",
                            field_tys.len(),
                            args.len()
                        ),
                        span,
                    ));
                }
                self.unify(expected_ty, &ret_ty, span)?;
                let mut typed_args = Vec::with_capacity(args.len());
                for (arg_pat, fty) in args.iter().zip(field_tys.iter()) {
                    typed_args.push(self.check_pattern(arg_pat, fty, bindings)?);
                }
                let kind = match ctor_kind {
                    CtorKind::Record { record_name } => TypedPatternKind::Record {
                        record_name,
                        type_args,
                        args: typed_args,
                    },
                    CtorKind::Variant {
                        adt_name,
                        variant_idx,
                        ..
                    } => TypedPatternKind::Variant {
                        adt_name,
                        variant_idx,
                        type_args,
                        args: typed_args,
                    },
                };
                Ok(TypedPattern {
                    kind,
                    ty: *ret_ty,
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
                EnvEntry::Ctor { kind, scheme } => {
                    let (ty, type_args) = self.instantiate(scheme);
                    let expr_kind = match kind {
                        CtorKind::Record { record_name } => TypedExprKind::RecordCtorRef {
                            record_name: record_name.clone(),
                            type_args,
                        },
                        CtorKind::Variant {
                            adt_name,
                            variant_idx,
                            variant_name,
                        } => TypedExprKind::VariantCtorRef {
                            adt_name: adt_name.clone(),
                            variant_idx: *variant_idx,
                            variant_name: variant_name.clone(),
                            type_args,
                        },
                    };
                    Ok(TypedExpr {
                        kind: expr_kind,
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

    /// Maranget-style pattern-matrix exhaustiveness check.
    /// Returns `Some(witness_vec)` if a value of `types` is not covered by `matrix`.
    fn find_missing_pattern(
        &mut self,
        types: &[Type],
        matrix: &[Vec<TypedPattern>],
    ) -> Option<Vec<String>> {
        if matrix.is_empty() {
            return Some(vec!["_".to_string(); types.len()]);
        }
        if types.is_empty() {
            return None;
        }

        let ty0 = self.resolve_deep(&types[0]);
        let rest_tys = &types[1..];

        match &ty0 {
            Type::Prim(PrimType::Unit) => {
                // Single constructor `nil` (arity 0)
                let spec: Vec<Vec<TypedPattern>> =
                    matrix.iter().map(|row| row[1..].to_vec()).collect();
                self.find_missing_pattern(rest_tys, &spec).map(|mut w| {
                    w.insert(0, "nil".to_string());
                    w
                })
            }
            Type::Prim(PrimType::Bool) => {
                let mut has_true = false;
                let mut has_false = false;
                for row in matrix {
                    match &row[0].kind {
                        TypedPatternKind::BoolLit(true) => has_true = true,
                        TypedPatternKind::BoolLit(false) => has_false = true,
                        _ => {}
                    }
                }
                if has_true && has_false {
                    for val in [true, false] {
                        let spec = specialize_bool(matrix, val);
                        if let Some(mut w) = self.find_missing_pattern(rest_tys, &spec) {
                            w.insert(0, val.to_string());
                            return Some(w);
                        }
                    }
                    None
                } else {
                    let def = default_matrix(matrix);
                    self.find_missing_pattern(rest_tys, &def).map(|mut w| {
                        let missing = if !has_true { "true" } else { "false" };
                        w.insert(0, missing.to_string());
                        w
                    })
                }
            }
            Type::Tuple(elem_tys) => {
                let arity = elem_tys.len();
                let spec = specialize_tuple(matrix, arity);
                let mut next_tys = elem_tys.clone();
                next_tys.extend_from_slice(rest_tys);
                self.find_missing_pattern(&next_tys, &spec).map(|w| {
                    let elem_w = w[..arity].join(" ");
                    let mut out = vec![format!("(tuple {elem_w})")];
                    out.extend_from_slice(&w[arity..]);
                    out
                })
            }
            Type::Named(name, type_args) if self.records.contains_key(name) => {
                let rec = self.records[name].clone();
                let mut subst = HashMap::new();
                for (&tv, arg) in rec.type_params.iter().zip(type_args.iter()) {
                    subst.insert(tv, arg.clone());
                }
                let field_tys: Vec<Type> = rec
                    .fields
                    .iter()
                    .map(|(_, fty)| subst_type(fty, &subst))
                    .collect();
                let arity = field_tys.len();
                let spec = specialize_record(matrix, arity);
                let mut next_tys = field_tys;
                next_tys.extend_from_slice(rest_tys);
                self.find_missing_pattern(&next_tys, &spec).map(|w| {
                    let witness = if arity == 0 {
                        format!("({name})")
                    } else {
                        format!("({name} {})", w[..arity].join(" "))
                    };
                    let mut out = vec![witness];
                    out.extend_from_slice(&w[arity..]);
                    out
                })
            }
            Type::Named(name, type_args) if self.adts.contains_key(name) => {
                let adt = self.adts[name].clone();
                let mut seen_variants = HashSet::new();
                for row in matrix {
                    if let TypedPatternKind::Variant { variant_idx, .. } = &row[0].kind {
                        seen_variants.insert(*variant_idx);
                    }
                }
                let mut subst = HashMap::new();
                for (&tv, arg) in adt.type_params.iter().zip(type_args.iter()) {
                    subst.insert(tv, arg.clone());
                }

                if seen_variants.len() == adt.variants.len() {
                    // All variants appear: specialize each variant individually
                    for (v_idx, v) in adt.variants.iter().enumerate() {
                        let field_tys: Vec<Type> =
                            v.fields.iter().map(|fty| subst_type(fty, &subst)).collect();
                        let arity = field_tys.len();
                        let spec = specialize_variant(matrix, v_idx, arity);
                        let mut next_tys = field_tys;
                        next_tys.extend_from_slice(rest_tys);
                        if let Some(w) = self.find_missing_pattern(&next_tys, &spec) {
                            let witness = if arity == 0 {
                                format!("({})", v.name)
                            } else {
                                format!("({} {})", v.name, w[..arity].join(" "))
                            };
                            let mut out = vec![witness];
                            out.extend_from_slice(&w[arity..]);
                            return Some(out);
                        }
                    }
                    None
                } else {
                    // Some variant does not appear in column 0: check wildcard/var rows only
                    let def = default_matrix(matrix);
                    self.find_missing_pattern(rest_tys, &def).map(|mut w| {
                        let missing = adt
                            .variants
                            .iter()
                            .enumerate()
                            .find(|(idx, _)| !seen_variants.contains(idx))
                            .map(|(_, v)| {
                                if v.fields.is_empty() {
                                    format!("({})", v.name)
                                } else {
                                    let blanks = vec!["_"; v.fields.len()].join(" ");
                                    format!("({} {blanks})", v.name)
                                }
                            })
                            .unwrap_or_else(|| "_".to_string());
                        w.insert(0, missing);
                        w
                    })
                }
            }
            _ => {
                // Infinite domain (numbers, char, func, unconstrained var): need wildcard/var
                let def = default_matrix(matrix);
                self.find_missing_pattern(rest_tys, &def).map(|mut w| {
                    w.insert(0, "_".to_string());
                    w
                })
            }
        }
    }
}

fn is_wildcard_like(pat: &TypedPattern) -> bool {
    matches!(
        pat.kind,
        TypedPatternKind::Wildcard | TypedPatternKind::Var(_)
    )
}

fn wildcard_pat() -> TypedPattern {
    TypedPattern {
        kind: TypedPatternKind::Wildcard,
        ty: Type::Prim(PrimType::Unit),
        span: Span::default(),
    }
}

fn default_matrix(matrix: &[Vec<TypedPattern>]) -> Vec<Vec<TypedPattern>> {
    matrix
        .iter()
        .filter(|row| is_wildcard_like(&row[0]))
        .map(|row| row[1..].to_vec())
        .collect()
}

fn specialize_bool(matrix: &[Vec<TypedPattern>], val: bool) -> Vec<Vec<TypedPattern>> {
    let mut out = Vec::new();
    for row in matrix {
        match &row[0].kind {
            TypedPatternKind::BoolLit(b) if *b == val => out.push(row[1..].to_vec()),
            TypedPatternKind::Wildcard | TypedPatternKind::Var(_) => out.push(row[1..].to_vec()),
            _ => {}
        }
    }
    out
}

fn specialize_tuple(matrix: &[Vec<TypedPattern>], arity: usize) -> Vec<Vec<TypedPattern>> {
    let mut out = Vec::new();
    for row in matrix {
        match &row[0].kind {
            TypedPatternKind::Tuple(sub) => {
                let mut r = sub.clone();
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            TypedPatternKind::Wildcard | TypedPatternKind::Var(_) => {
                let mut r = vec![wildcard_pat(); arity];
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            _ => {}
        }
    }
    out
}

fn specialize_record(matrix: &[Vec<TypedPattern>], arity: usize) -> Vec<Vec<TypedPattern>> {
    let mut out = Vec::new();
    for row in matrix {
        match &row[0].kind {
            TypedPatternKind::Record { args, .. } => {
                let mut r = args.clone();
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            TypedPatternKind::Wildcard | TypedPatternKind::Var(_) => {
                let mut r = vec![wildcard_pat(); arity];
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            _ => {}
        }
    }
    out
}

fn specialize_variant(
    matrix: &[Vec<TypedPattern>],
    target_idx: usize,
    arity: usize,
) -> Vec<Vec<TypedPattern>> {
    let mut out = Vec::new();
    for row in matrix {
        match &row[0].kind {
            TypedPatternKind::Variant {
                variant_idx, args, ..
            } if *variant_idx == target_idx => {
                let mut r = args.clone();
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            TypedPatternKind::Wildcard | TypedPatternKind::Var(_) => {
                let mut r = vec![wildcard_pat(); arity];
                r.extend_from_slice(&row[1..]);
                out.push(r);
            }
            _ => {}
        }
    }
    out
}

fn subst_type(ty: &Type, subst: &HashMap<TypeVarId, Type>) -> Type {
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

fn collect_pattern_binders(pat: &Pattern, bound: &mut HashSet<String>) {
    match pat {
        Pattern::Var(name) => {
            bound.insert(name.clone());
        }
        Pattern::Tuple(subs) | Pattern::Ctor { args: subs, .. } => {
            for p in subs {
                collect_pattern_binders(&p.node, bound);
            }
        }
        Pattern::Wildcard
        | Pattern::IntLit(_, _)
        | Pattern::FloatLit(_, _)
        | Pattern::BoolLit(_)
        | Pattern::CharLit(_)
        | Pattern::StrLit(_)
        | Pattern::NilLit => {}
    }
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
        | Expr::StrLit(_)
        | Expr::NilLit => {}
        Expr::Var(name) => {
            if !bound.contains(name) && defn_map.contains_key(name) && !out.contains(name) {
                out.push(name.clone());
            }
        }
        Expr::Tuple(elems) | Expr::Array(elems) => {
            for e in elems {
                collect_expr_refs(&e.node, bound, defn_map, out);
            }
        }
        Expr::FieldGet { target, .. } => {
            collect_expr_refs(&target.node, bound, defn_map, out);
        }
        Expr::Match { scrutinee, arms } => {
            collect_expr_refs(&scrutinee.node, bound, defn_map, out);
            for arm in arms {
                let mut arm_bound = bound.clone();
                collect_pattern_binders(&arm.pattern.node, &mut arm_bound);
                for e in &arm.body {
                    collect_expr_refs(&e.node, &mut arm_bound, defn_map, out);
                }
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
        Expr::LetRec { bindings, body } => {
            let mut local_bound = bound.clone();
            for b in bindings {
                local_bound.insert(b.name.clone());
            }
            for b in bindings {
                let mut fn_bound = local_bound.clone();
                for p in &b.params {
                    fn_bound.insert(p.name.clone());
                }
                for e in &b.body {
                    collect_expr_refs(&e.node, &mut fn_bound, defn_map, out);
                }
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

#[cfg(test)]
mod tests {
    use super::*;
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
}
