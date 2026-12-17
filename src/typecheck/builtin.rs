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
    Unreachable,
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
    // Numeric & character conversions
    I32ToI64,
    I32ToI64U,
    I64ToI32,
    I32ToF32,
    I32ToF64,
    I64ToF32,
    I64ToF64,
    F32ToF64,
    F64ToF32,
    F32ToI32,
    F32ToI64,
    F64ToI32,
    F64ToI64,
    CharToI32,
    I32ToChar,
    // Wasm-native math
    Sqrt,
    Floor,
    Ceil,
    Trunc,
    Nearest,
    Abs,
    Min,
    Max,
    // Integer bitwise & bit-counting
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    ShrU,
    ShrS,
    Rotl,
    Rotr,
    Clz,
    Ctz,
    Popcnt,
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
            "unreachable" => Some(Builtin::Unreachable),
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
            "i32->i64" => Some(Builtin::I32ToI64),
            "i32->i64-u" => Some(Builtin::I32ToI64U),
            "i64->i32" => Some(Builtin::I64ToI32),
            "i32->f32" => Some(Builtin::I32ToF32),
            "i32->f64" => Some(Builtin::I32ToF64),
            "i64->f32" => Some(Builtin::I64ToF32),
            "i64->f64" => Some(Builtin::I64ToF64),
            "f32->f64" => Some(Builtin::F32ToF64),
            "f64->f32" => Some(Builtin::F64ToF32),
            "f32->i32" => Some(Builtin::F32ToI32),
            "f32->i64" => Some(Builtin::F32ToI64),
            "f64->i32" => Some(Builtin::F64ToI32),
            "f64->i64" => Some(Builtin::F64ToI64),
            "char->i32" => Some(Builtin::CharToI32),
            "i32->char" => Some(Builtin::I32ToChar),
            "sqrt" => Some(Builtin::Sqrt),
            "floor" => Some(Builtin::Floor),
            "ceil" => Some(Builtin::Ceil),
            "trunc" => Some(Builtin::Trunc),
            "nearest" => Some(Builtin::Nearest),
            "abs" => Some(Builtin::Abs),
            "min" => Some(Builtin::Min),
            "max" => Some(Builtin::Max),
            "bit-and" => Some(Builtin::BitAnd),
            "bit-or" => Some(Builtin::BitOr),
            "bit-xor" => Some(Builtin::BitXor),
            "bit-not" => Some(Builtin::BitNot),
            "shl" => Some(Builtin::Shl),
            "shr-u" => Some(Builtin::ShrU),
            "shr-s" => Some(Builtin::ShrS),
            "rotl" => Some(Builtin::Rotl),
            "rotr" => Some(Builtin::Rotr),
            "clz" => Some(Builtin::Clz),
            "ctz" => Some(Builtin::Ctz),
            "popcnt" => Some(Builtin::Popcnt),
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
            Builtin::Unreachable => "unreachable",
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
            Builtin::I32ToI64 => "i32->i64",
            Builtin::I32ToI64U => "i32->i64-u",
            Builtin::I64ToI32 => "i64->i32",
            Builtin::I32ToF32 => "i32->f32",
            Builtin::I32ToF64 => "i32->f64",
            Builtin::I64ToF32 => "i64->f32",
            Builtin::I64ToF64 => "i64->f64",
            Builtin::F32ToF64 => "f32->f64",
            Builtin::F64ToF32 => "f64->f32",
            Builtin::F32ToI32 => "f32->i32",
            Builtin::F32ToI64 => "f32->i64",
            Builtin::F64ToI32 => "f64->i32",
            Builtin::F64ToI64 => "f64->i64",
            Builtin::CharToI32 => "char->i32",
            Builtin::I32ToChar => "i32->char",
            Builtin::Sqrt => "sqrt",
            Builtin::Floor => "floor",
            Builtin::Ceil => "ceil",
            Builtin::Trunc => "trunc",
            Builtin::Nearest => "nearest",
            Builtin::Abs => "abs",
            Builtin::Min => "min",
            Builtin::Max => "max",
            Builtin::BitAnd => "bit-and",
            Builtin::BitOr => "bit-or",
            Builtin::BitXor => "bit-xor",
            Builtin::BitNot => "bit-not",
            Builtin::Shl => "shl",
            Builtin::ShrU => "shr-u",
            Builtin::ShrS => "shr-s",
            Builtin::Rotl => "rotl",
            Builtin::Rotr => "rotr",
            Builtin::Clz => "clz",
            Builtin::Ctz => "ctz",
            Builtin::Popcnt => "popcnt",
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
            Builtin::Unreachable => {
                let a = self.fresh_ty(Constraint::Any);
                let ty = Type::Func(vec![], Box::new(a.clone()));
                (ty, vec![a])
            }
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
            Builtin::I32ToI64 | Builtin::I32ToI64U => (
                Type::Func(
                    vec![Type::Prim(PrimType::I32)],
                    Box::new(Type::Prim(PrimType::I64)),
                ),
                vec![],
            ),
            Builtin::I64ToI32 => (
                Type::Func(
                    vec![Type::Prim(PrimType::I64)],
                    Box::new(Type::Prim(PrimType::I32)),
                ),
                vec![],
            ),
            Builtin::I32ToF32 => (
                Type::Func(
                    vec![Type::Prim(PrimType::I32)],
                    Box::new(Type::Prim(PrimType::F32)),
                ),
                vec![],
            ),
            Builtin::I32ToF64 => (
                Type::Func(
                    vec![Type::Prim(PrimType::I32)],
                    Box::new(Type::Prim(PrimType::F64)),
                ),
                vec![],
            ),
            Builtin::I64ToF32 => (
                Type::Func(
                    vec![Type::Prim(PrimType::I64)],
                    Box::new(Type::Prim(PrimType::F32)),
                ),
                vec![],
            ),
            Builtin::I64ToF64 => (
                Type::Func(
                    vec![Type::Prim(PrimType::I64)],
                    Box::new(Type::Prim(PrimType::F64)),
                ),
                vec![],
            ),
            Builtin::F32ToF64 => (
                Type::Func(
                    vec![Type::Prim(PrimType::F32)],
                    Box::new(Type::Prim(PrimType::F64)),
                ),
                vec![],
            ),
            Builtin::F64ToF32 => (
                Type::Func(
                    vec![Type::Prim(PrimType::F64)],
                    Box::new(Type::Prim(PrimType::F32)),
                ),
                vec![],
            ),
            Builtin::F32ToI32 => (
                Type::Func(
                    vec![Type::Prim(PrimType::F32)],
                    Box::new(Type::Prim(PrimType::I32)),
                ),
                vec![],
            ),
            Builtin::F32ToI64 => (
                Type::Func(
                    vec![Type::Prim(PrimType::F32)],
                    Box::new(Type::Prim(PrimType::I64)),
                ),
                vec![],
            ),
            Builtin::F64ToI32 => (
                Type::Func(
                    vec![Type::Prim(PrimType::F64)],
                    Box::new(Type::Prim(PrimType::I32)),
                ),
                vec![],
            ),
            Builtin::F64ToI64 => (
                Type::Func(
                    vec![Type::Prim(PrimType::F64)],
                    Box::new(Type::Prim(PrimType::I64)),
                ),
                vec![],
            ),
            Builtin::CharToI32 => (
                Type::Func(
                    vec![Type::Prim(PrimType::Char)],
                    Box::new(Type::Prim(PrimType::I32)),
                ),
                vec![],
            ),
            Builtin::I32ToChar => (
                Type::Func(
                    vec![Type::Prim(PrimType::I32)],
                    Box::new(Type::Prim(PrimType::Char)),
                ),
                vec![],
            ),
            Builtin::Sqrt | Builtin::Floor | Builtin::Ceil | Builtin::Trunc | Builtin::Nearest => {
                let a = self.fresh_ty(Constraint::FLOAT);
                let ty = Type::Func(vec![a.clone()], Box::new(a.clone()));
                (ty, vec![a])
            }
            Builtin::Abs => {
                let a = self.fresh_ty(Constraint::NUM);
                let ty = Type::Func(vec![a.clone()], Box::new(a.clone()));
                (ty, vec![a])
            }
            Builtin::Min | Builtin::Max => {
                let a = self.fresh_ty(Constraint::NUM);
                let ty = Type::Func(vec![a.clone(), a.clone()], Box::new(a.clone()));
                (ty, vec![a])
            }
            Builtin::BitNot | Builtin::Clz | Builtin::Ctz | Builtin::Popcnt => {
                let a = self.fresh_ty(Constraint::INT);
                let ty = Type::Func(vec![a.clone()], Box::new(a.clone()));
                (ty, vec![a])
            }
            Builtin::BitAnd
            | Builtin::BitOr
            | Builtin::BitXor
            | Builtin::Shl
            | Builtin::ShrU
            | Builtin::ShrS
            | Builtin::Rotl
            | Builtin::Rotr => {
                let a = self.fresh_ty(Constraint::INT);
                let ty = Type::Func(vec![a.clone(), a.clone()], Box::new(a.clone()));
                (ty, vec![a])
            }
        }
    }
}
