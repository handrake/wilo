use crate::span::{Span, Spanned};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimType {
    I32,
    I64,
    F32,
    F64,
    Bool,
    Char,
    Unit,
    Str,
    Bytes,
    BytesBuilder,
    SpecInt,
}

impl PrimType {
    pub fn as_str(self) -> &'static str {
        match self {
            PrimType::I32 => "i32",
            PrimType::I64 => "i64",
            PrimType::F32 => "f32",
            PrimType::F64 => "f64",
            PrimType::Bool => "bool",
            PrimType::Char => "char",
            PrimType::Unit => "unit",
            PrimType::Str => "str",
            PrimType::Bytes => "bytes",
            PrimType::BytesBuilder => "bytes-builder",
            PrimType::SpecInt => "int",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntWidth {
    I32,
    I64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatWidth {
    F32,
    F64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeExpr {
    Prim(PrimType),
    Func(Vec<TypeExpr>, Box<TypeExpr>),
    Tuple(Vec<TypeExpr>),
    Array(Box<TypeExpr>),
    Named(String, Vec<TypeExpr>, Span),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub is_ghost: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LetBinding {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub value: Spanned<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectAnnotation {
    Pure,
    Total,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnsuresClause {
    pub ret_binder: Option<(String, Span)>,
    pub exprs: Vec<Spanned<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contract {
    pub requires: Vec<Spanned<Expr>>,
    pub ensures: Vec<EnsuresClause>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LetRecBinding {
    pub name: String,
    pub effect: Option<EffectAnnotation>,
    pub ty: Option<TypeExpr>,
    pub params: Vec<Param>,
    pub ret_ty: Option<TypeExpr>,
    pub contract: Contract,
    pub body: Vec<Spanned<Expr>>,
    pub fn_span: Span,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordField {
    pub name: String,
    pub ty: TypeExpr,
    pub is_ghost: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InvariantClause {
    pub binders: Vec<(String, Span)>,
    pub exprs: Vec<Spanned<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordDef {
    pub name: String,
    pub type_params: Vec<(String, Span)>,
    pub fields: Vec<RecordField>,
    pub invariants: Vec<InvariantClause>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VariantDef {
    pub name: String,
    pub fields: Vec<TypeExpr>,
    pub ghost_fields: Vec<bool>,
    pub invariant: Option<InvariantClause>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdtDef {
    pub name: String,
    pub type_params: Vec<(String, Span)>,
    pub variants: Vec<VariantDef>,
    pub invariants: Vec<InvariantClause>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Defn {
    pub name: String,
    pub effect: Option<EffectAnnotation>,
    pub params: Vec<Param>,
    pub ret_ty: Option<TypeExpr>,
    pub contract: Contract,
    pub body: Vec<Spanned<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DefSpec {
    pub name: String,
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    pub body: Vec<Spanned<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldAccess {
    Index(usize, Span),
    Name(String, Span),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Wildcard,
    Var(String),
    IntLit(i128, Option<IntWidth>),
    FloatLit(f64, Option<FloatWidth>),
    BoolLit(bool),
    CharLit(char),
    StrLit(String),
    NilLit,
    Tuple(Vec<Spanned<Pattern>>),
    Ctor {
        name: String,
        args: Vec<Spanned<Pattern>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: Spanned<Pattern>,
    pub body: Vec<Spanned<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    IntLit(i128, Option<IntWidth>),
    FloatLit(f64, Option<FloatWidth>),
    BoolLit(bool),
    CharLit(char),
    StrLit(String),
    NilLit,
    Var(String),
    Tuple(Vec<Spanned<Expr>>),
    FieldGet {
        target: Box<Spanned<Expr>>,
        field: FieldAccess,
    },
    Match {
        scrutinee: Box<Spanned<Expr>>,
        arms: Vec<MatchArm>,
    },
    Let {
        bindings: Vec<LetBinding>,
        body: Vec<Spanned<Expr>>,
    },
    LetRec {
        bindings: Vec<LetRecBinding>,
        body: Vec<Spanned<Expr>>,
    },
    Array(Vec<Spanned<Expr>>),
    Fn {
        params: Vec<Param>,
        ret_ty: Option<TypeExpr>,
        body: Vec<Spanned<Expr>>,
    },
    If {
        cond: Box<Spanned<Expr>>,
        then_br: Box<Spanned<Expr>>,
        else_br: Box<Spanned<Expr>>,
    },
    Do(Vec<Spanned<Expr>>),
    As {
        ty: TypeExpr,
        expr: Box<Spanned<Expr>>,
    },
    Call {
        callee: Box<Spanned<Expr>>,
        args: Vec<Spanned<Expr>>,
    },
    Implies {
        lhs: Box<Spanned<Expr>>,
        rhs: Box<Spanned<Expr>>,
    },
    Iff {
        lhs: Box<Spanned<Expr>>,
        rhs: Box<Spanned<Expr>>,
    },
    Forall {
        binders: Vec<Param>,
        body: Box<Spanned<Expr>>,
    },
    Exists {
        binders: Vec<Param>,
        body: Box<Spanned<Expr>>,
    },
    Ghost(Box<Spanned<Expr>>),
    LetGhost {
        bindings: Vec<LetBinding>,
        body: Vec<Spanned<Expr>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub records: Vec<RecordDef>,
    pub adts: Vec<AdtDef>,
    pub defns: Vec<Defn>,
    pub specs: Vec<DefSpec>,
}
