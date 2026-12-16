use crate::ast::PrimType;
use crate::types::{Constraint, Type};

use super::TypeChecker;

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

impl TypeChecker {
    pub(super) fn instantiate_builtin(&mut self, builtin: Builtin) -> (Type, Vec<Type>) {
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
}
