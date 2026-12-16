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
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LetBinding {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub value: Spanned<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Defn {
    pub name: String,
    pub params: Vec<Param>,
    pub ret_ty: Option<TypeExpr>,
    pub body: Vec<Spanned<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    IntLit(i128, Option<IntWidth>),
    FloatLit(f64, Option<FloatWidth>),
    BoolLit(bool),
    CharLit(char),
    NilLit,
    Var(String),
    Let {
        bindings: Vec<LetBinding>,
        body: Vec<Spanned<Expr>>,
    },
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub defns: Vec<Defn>,
}
