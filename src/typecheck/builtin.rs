use crate::ast::PrimType;
use crate::types::{Constraint, FuncQuals, Qualifier, Type};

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
    Hash,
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
    // Bytes & mutable bytes-builder
    BytesEmpty,
    BytesLen,
    BytesGet,
    BytesGetI32Le,
    BytesGetI32Be,
    BytesGetI64Le,
    BytesGetI64Be,
    BytesSlice,
    BytesConcat,
    BytesFromStr,
    BytesValidUtf8,
    BytesToStr,
    BytesBuilderNew,
    BytesBuilderWithCapacity,
    BytesBuilderZeroed,
    BytesBuilderLen,
    BytesBuilderGet,
    BytesBuilderSet,
    BytesBuilderSetI32Le,
    BytesBuilderSetI32Be,
    BytesBuilderSetI64Le,
    BytesBuilderSetI64Be,
    BytesBuilderPush,
    BytesBuilderPushBytes,
    BytesBuilderPushI32Le,
    BytesBuilderPushI32Be,
    BytesBuilderPushI64Le,
    BytesBuilderPushI64Be,
    BytesBuilderFreeze,
    BytesMakeUniq,
    BytesCloneUniq,
    BytesSetInPlace,
    BytesSwapInPlace,
    ArrayMake,
    ArrayMakeUniq,
    ArrayCloneUniq,
    ArrayInit,
    ArrayLen,
    ArrayGet,
    ArraySet,
    ArraySetInPlace,
    ArraySwapInPlace,
    ArraySlice,
    ArrayConcat,
    ArrayPush,
    ArrayInsert,
    ArrayRemove,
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
            "hash" => Some(Builtin::Hash),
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
            "bytes-empty" => Some(Builtin::BytesEmpty),
            "bytes-len" => Some(Builtin::BytesLen),
            "bytes-get" => Some(Builtin::BytesGet),
            "bytes-get-i32-le" => Some(Builtin::BytesGetI32Le),
            "bytes-get-i32-be" => Some(Builtin::BytesGetI32Be),
            "bytes-get-i64-le" => Some(Builtin::BytesGetI64Le),
            "bytes-get-i64-be" => Some(Builtin::BytesGetI64Be),
            "bytes-slice" => Some(Builtin::BytesSlice),
            "bytes-concat" => Some(Builtin::BytesConcat),
            "bytes-from-str" => Some(Builtin::BytesFromStr),
            "bytes-valid-utf8?" => Some(Builtin::BytesValidUtf8),
            "bytes-to-str" => Some(Builtin::BytesToStr),
            "bytes-builder-new" => Some(Builtin::BytesBuilderNew),
            "bytes-builder-with-capacity" => Some(Builtin::BytesBuilderWithCapacity),
            "bytes-builder-zeroed" => Some(Builtin::BytesBuilderZeroed),
            "bytes-builder-len" => Some(Builtin::BytesBuilderLen),
            "bytes-builder-get" => Some(Builtin::BytesBuilderGet),
            "bytes-builder-set" => Some(Builtin::BytesBuilderSet),
            "bytes-builder-set-i32-le" => Some(Builtin::BytesBuilderSetI32Le),
            "bytes-builder-set-i32-be" => Some(Builtin::BytesBuilderSetI32Be),
            "bytes-builder-set-i64-le" => Some(Builtin::BytesBuilderSetI64Le),
            "bytes-builder-set-i64-be" => Some(Builtin::BytesBuilderSetI64Be),
            "bytes-builder-push" => Some(Builtin::BytesBuilderPush),
            "bytes-builder-push-bytes" => Some(Builtin::BytesBuilderPushBytes),
            "bytes-builder-push-i32-le" => Some(Builtin::BytesBuilderPushI32Le),
            "bytes-builder-push-i32-be" => Some(Builtin::BytesBuilderPushI32Be),
            "bytes-builder-push-i64-le" => Some(Builtin::BytesBuilderPushI64Le),
            "bytes-builder-push-i64-be" => Some(Builtin::BytesBuilderPushI64Be),
            "bytes-builder-freeze" => Some(Builtin::BytesBuilderFreeze),
            "bytes-make-uniq" => Some(Builtin::BytesMakeUniq),
            "bytes-clone-uniq" => Some(Builtin::BytesCloneUniq),
            "bytes-set!" => Some(Builtin::BytesSetInPlace),
            "bytes-swap!" => Some(Builtin::BytesSwapInPlace),
            "array-make" => Some(Builtin::ArrayMake),
            "array-make-uniq" => Some(Builtin::ArrayMakeUniq),
            "array-clone-uniq" => Some(Builtin::ArrayCloneUniq),
            "array-init" => Some(Builtin::ArrayInit),
            "array-len" => Some(Builtin::ArrayLen),
            "array-get" => Some(Builtin::ArrayGet),
            "array-set" => Some(Builtin::ArraySet),
            "array-set!" => Some(Builtin::ArraySetInPlace),
            "array-swap!" => Some(Builtin::ArraySwapInPlace),
            "array-slice" => Some(Builtin::ArraySlice),
            "array-concat" => Some(Builtin::ArrayConcat),
            "array-push" => Some(Builtin::ArrayPush),
            "array-insert" => Some(Builtin::ArrayInsert),
            "array-remove" => Some(Builtin::ArrayRemove),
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
            Builtin::Hash => "hash",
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
            Builtin::BytesEmpty => "bytes-empty",
            Builtin::BytesLen => "bytes-len",
            Builtin::BytesGet => "bytes-get",
            Builtin::BytesGetI32Le => "bytes-get-i32-le",
            Builtin::BytesGetI32Be => "bytes-get-i32-be",
            Builtin::BytesGetI64Le => "bytes-get-i64-le",
            Builtin::BytesGetI64Be => "bytes-get-i64-be",
            Builtin::BytesSlice => "bytes-slice",
            Builtin::BytesConcat => "bytes-concat",
            Builtin::BytesFromStr => "bytes-from-str",
            Builtin::BytesValidUtf8 => "bytes-valid-utf8?",
            Builtin::BytesToStr => "bytes-to-str",
            Builtin::BytesBuilderNew => "bytes-builder-new",
            Builtin::BytesBuilderWithCapacity => "bytes-builder-with-capacity",
            Builtin::BytesBuilderZeroed => "bytes-builder-zeroed",
            Builtin::BytesBuilderLen => "bytes-builder-len",
            Builtin::BytesBuilderGet => "bytes-builder-get",
            Builtin::BytesBuilderSet => "bytes-builder-set",
            Builtin::BytesBuilderSetI32Le => "bytes-builder-set-i32-le",
            Builtin::BytesBuilderSetI32Be => "bytes-builder-set-i32-be",
            Builtin::BytesBuilderSetI64Le => "bytes-builder-set-i64-le",
            Builtin::BytesBuilderSetI64Be => "bytes-builder-set-i64-be",
            Builtin::BytesBuilderPush => "bytes-builder-push",
            Builtin::BytesBuilderPushBytes => "bytes-builder-push-bytes",
            Builtin::BytesBuilderPushI32Le => "bytes-builder-push-i32-le",
            Builtin::BytesBuilderPushI32Be => "bytes-builder-push-i32-be",
            Builtin::BytesBuilderPushI64Le => "bytes-builder-push-i64-le",
            Builtin::BytesBuilderPushI64Be => "bytes-builder-push-i64-be",
            Builtin::BytesBuilderFreeze => "bytes-builder-freeze",
            Builtin::BytesMakeUniq => "bytes-make-uniq",
            Builtin::BytesCloneUniq => "bytes-clone-uniq",
            Builtin::BytesSetInPlace => "bytes-set!",
            Builtin::BytesSwapInPlace => "bytes-swap!",
            Builtin::ArrayMake => "array-make",
            Builtin::ArrayMakeUniq => "array-make-uniq",
            Builtin::ArrayCloneUniq => "array-clone-uniq",
            Builtin::ArrayInit => "array-init",
            Builtin::ArrayLen => "array-len",
            Builtin::ArrayGet => "array-get",
            Builtin::ArraySet => "array-set",
            Builtin::ArraySetInPlace => "array-set!",
            Builtin::ArraySwapInPlace => "array-swap!",
            Builtin::ArraySlice => "array-slice",
            Builtin::ArrayConcat => "array-concat",
            Builtin::ArrayPush => "array-push",
            Builtin::ArrayInsert => "array-insert",
            Builtin::ArrayRemove => "array-remove",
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

    pub fn func_quals(self) -> FuncQuals {
        use Qualifier::{Read, Shared, Uniq};
        match self {
            // Unique producers / in-place mutators
            Builtin::ArrayMakeUniq | Builtin::BytesMakeUniq => FuncQuals {
                params: vec![Shared, Shared],
                ret: Uniq,
            },
            Builtin::ArrayCloneUniq | Builtin::BytesCloneUniq => FuncQuals {
                params: vec![Read],
                ret: Uniq,
            },
            Builtin::ArraySetInPlace
            | Builtin::ArraySwapInPlace
            | Builtin::BytesSetInPlace
            | Builtin::BytesSwapInPlace => FuncQuals {
                params: vec![Uniq, Shared, Shared],
                ret: Uniq,
            },

            // Read-only array & bytes operations (borrow without consuming `uniq`)
            Builtin::ArrayLen
            | Builtin::BytesLen
            | Builtin::BytesValidUtf8
            | Builtin::BytesToStr
            | Builtin::Hash => FuncQuals {
                params: vec![Read],
                ret: Shared,
            },
            Builtin::ArrayGet
            | Builtin::ArrayPush
            | Builtin::ArrayRemove
            | Builtin::BytesGet
            | Builtin::BytesGetI32Le
            | Builtin::BytesGetI32Be
            | Builtin::BytesGetI64Le
            | Builtin::BytesGetI64Be => FuncQuals {
                params: vec![Read, Shared],
                ret: Shared,
            },
            Builtin::ArraySet
            | Builtin::ArraySlice
            | Builtin::ArrayInsert
            | Builtin::BytesSlice => FuncQuals {
                params: vec![Read, Shared, Shared],
                ret: Shared,
            },
            Builtin::ArrayConcat
            | Builtin::BytesConcat
            | Builtin::Eq
            | Builtin::Ne
            | Builtin::Lt
            | Builtin::Le
            | Builtin::Gt
            | Builtin::Ge => FuncQuals {
                params: vec![Read, Read],
                ret: Shared,
            },
            Builtin::BytesBuilderPushBytes => FuncQuals {
                params: vec![Shared, Read],
                ret: Shared,
            },

            // 0-arg built-ins
            Builtin::ClockNs
            | Builtin::Unreachable
            | Builtin::BytesEmpty
            | Builtin::BytesBuilderNew => FuncQuals::all_shared(0),

            // 1-arg built-ins
            Builtin::Neg
            | Builtin::Not
            | Builtin::PrintChar
            | Builtin::PrintI64
            | Builtin::Assert
            | Builtin::StrLen
            | Builtin::PrintStr
            | Builtin::Println
            | Builtin::BytesFromStr
            | Builtin::BytesBuilderWithCapacity
            | Builtin::BytesBuilderZeroed
            | Builtin::BytesBuilderLen
            | Builtin::BytesBuilderFreeze
            | Builtin::I32ToI64
            | Builtin::I32ToI64U
            | Builtin::I64ToI32
            | Builtin::I32ToF32
            | Builtin::I32ToF64
            | Builtin::I64ToF32
            | Builtin::I64ToF64
            | Builtin::F32ToF64
            | Builtin::F64ToF32
            | Builtin::F32ToI32
            | Builtin::F32ToI64
            | Builtin::F64ToI32
            | Builtin::F64ToI64
            | Builtin::CharToI32
            | Builtin::I32ToChar
            | Builtin::Sqrt
            | Builtin::Floor
            | Builtin::Ceil
            | Builtin::Trunc
            | Builtin::Nearest
            | Builtin::Abs
            | Builtin::BitNot
            | Builtin::Clz
            | Builtin::Ctz
            | Builtin::Popcnt => FuncQuals::all_shared(1),

            // 2-arg built-ins
            Builtin::Add
            | Builtin::Sub
            | Builtin::Mul
            | Builtin::Div
            | Builtin::Rem
            | Builtin::StrByteAt
            | Builtin::StrConcat
            | Builtin::BytesBuilderGet
            | Builtin::BytesBuilderPush
            | Builtin::BytesBuilderPushI32Le
            | Builtin::BytesBuilderPushI32Be
            | Builtin::BytesBuilderPushI64Le
            | Builtin::BytesBuilderPushI64Be
            | Builtin::ArrayMake
            | Builtin::ArrayInit
            | Builtin::Min
            | Builtin::Max
            | Builtin::BitAnd
            | Builtin::BitOr
            | Builtin::BitXor
            | Builtin::Shl
            | Builtin::ShrU
            | Builtin::ShrS
            | Builtin::Rotl
            | Builtin::Rotr => FuncQuals::all_shared(2),

            // 3-arg built-ins
            Builtin::StrSlice
            | Builtin::BytesBuilderSet
            | Builtin::BytesBuilderSetI32Le
            | Builtin::BytesBuilderSetI32Be
            | Builtin::BytesBuilderSetI64Le
            | Builtin::BytesBuilderSetI64Be => FuncQuals::all_shared(3),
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
            Builtin::Hash => {
                let a = self.fresh_ty(Constraint::HASH);
                let ty = Type::Func(vec![a.clone()], Box::new(Type::Prim(PrimType::I64)));
                (ty, vec![a])
            }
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
            Builtin::BytesEmpty => (
                Type::Func(vec![], Box::new(Type::Prim(PrimType::Bytes))),
                vec![],
            ),
            Builtin::BytesLen => (
                Type::Func(
                    vec![Type::Prim(PrimType::Bytes)],
                    Box::new(Type::Prim(PrimType::I64)),
                ),
                vec![],
            ),
            Builtin::BytesGet | Builtin::BytesGetI32Le | Builtin::BytesGetI32Be => (
                Type::Func(
                    vec![Type::Prim(PrimType::Bytes), Type::Prim(PrimType::I64)],
                    Box::new(Type::Prim(PrimType::I32)),
                ),
                vec![],
            ),
            Builtin::BytesGetI64Le | Builtin::BytesGetI64Be => (
                Type::Func(
                    vec![Type::Prim(PrimType::Bytes), Type::Prim(PrimType::I64)],
                    Box::new(Type::Prim(PrimType::I64)),
                ),
                vec![],
            ),
            Builtin::BytesSlice => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::Bytes),
                        Type::Prim(PrimType::I64),
                        Type::Prim(PrimType::I64),
                    ],
                    Box::new(Type::Prim(PrimType::Bytes)),
                ),
                vec![],
            ),
            Builtin::BytesConcat => (
                Type::Func(
                    vec![Type::Prim(PrimType::Bytes), Type::Prim(PrimType::Bytes)],
                    Box::new(Type::Prim(PrimType::Bytes)),
                ),
                vec![],
            ),
            Builtin::BytesFromStr => (
                Type::Func(
                    vec![Type::Prim(PrimType::Str)],
                    Box::new(Type::Prim(PrimType::Bytes)),
                ),
                vec![],
            ),
            Builtin::BytesValidUtf8 => (
                Type::Func(
                    vec![Type::Prim(PrimType::Bytes)],
                    Box::new(Type::Prim(PrimType::Bool)),
                ),
                vec![],
            ),
            Builtin::BytesToStr => (
                Type::Func(
                    vec![Type::Prim(PrimType::Bytes)],
                    Box::new(Type::Prim(PrimType::Str)),
                ),
                vec![],
            ),
            Builtin::BytesBuilderNew => (
                Type::Func(vec![], Box::new(Type::Prim(PrimType::BytesBuilder))),
                vec![],
            ),
            Builtin::BytesBuilderWithCapacity | Builtin::BytesBuilderZeroed => (
                Type::Func(
                    vec![Type::Prim(PrimType::I64)],
                    Box::new(Type::Prim(PrimType::BytesBuilder)),
                ),
                vec![],
            ),
            Builtin::BytesBuilderLen => (
                Type::Func(
                    vec![Type::Prim(PrimType::BytesBuilder)],
                    Box::new(Type::Prim(PrimType::I64)),
                ),
                vec![],
            ),
            Builtin::BytesBuilderGet => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::BytesBuilder),
                        Type::Prim(PrimType::I64),
                    ],
                    Box::new(Type::Prim(PrimType::I32)),
                ),
                vec![],
            ),
            Builtin::BytesBuilderSet
            | Builtin::BytesBuilderSetI32Le
            | Builtin::BytesBuilderSetI32Be => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::BytesBuilder),
                        Type::Prim(PrimType::I64),
                        Type::Prim(PrimType::I32),
                    ],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                vec![],
            ),
            Builtin::BytesBuilderSetI64Le | Builtin::BytesBuilderSetI64Be => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::BytesBuilder),
                        Type::Prim(PrimType::I64),
                        Type::Prim(PrimType::I64),
                    ],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                vec![],
            ),
            Builtin::BytesBuilderPush
            | Builtin::BytesBuilderPushI32Le
            | Builtin::BytesBuilderPushI32Be => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::BytesBuilder),
                        Type::Prim(PrimType::I32),
                    ],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                vec![],
            ),
            Builtin::BytesBuilderPushBytes => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::BytesBuilder),
                        Type::Prim(PrimType::Bytes),
                    ],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                vec![],
            ),
            Builtin::BytesBuilderPushI64Le | Builtin::BytesBuilderPushI64Be => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::BytesBuilder),
                        Type::Prim(PrimType::I64),
                    ],
                    Box::new(Type::Prim(PrimType::Unit)),
                ),
                vec![],
            ),
            Builtin::BytesBuilderFreeze => (
                Type::Func(
                    vec![Type::Prim(PrimType::BytesBuilder)],
                    Box::new(Type::Prim(PrimType::Bytes)),
                ),
                vec![],
            ),
            Builtin::BytesMakeUniq => (
                Type::Func(
                    vec![Type::Prim(PrimType::I64), Type::Prim(PrimType::I32)],
                    Box::new(Type::Prim(PrimType::Bytes)),
                ),
                vec![],
            ),
            Builtin::BytesCloneUniq => (
                Type::Func(
                    vec![Type::Prim(PrimType::Bytes)],
                    Box::new(Type::Prim(PrimType::Bytes)),
                ),
                vec![],
            ),
            Builtin::BytesSetInPlace => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::Bytes),
                        Type::Prim(PrimType::I64),
                        Type::Prim(PrimType::I32),
                    ],
                    Box::new(Type::Prim(PrimType::Bytes)),
                ),
                vec![],
            ),
            Builtin::BytesSwapInPlace => (
                Type::Func(
                    vec![
                        Type::Prim(PrimType::Bytes),
                        Type::Prim(PrimType::I64),
                        Type::Prim(PrimType::I64),
                    ],
                    Box::new(Type::Prim(PrimType::Bytes)),
                ),
                vec![],
            ),
            Builtin::ArrayMake | Builtin::ArrayMakeUniq => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(vec![Type::Prim(PrimType::I64), a.clone()], Box::new(arr_a));
                (ty, vec![a])
            }
            Builtin::ArrayCloneUniq => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(vec![arr_a.clone()], Box::new(arr_a));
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
            Builtin::ArraySet | Builtin::ArraySetInPlace => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(
                    vec![arr_a.clone(), Type::Prim(PrimType::I64), a.clone()],
                    Box::new(arr_a),
                );
                (ty, vec![a])
            }
            Builtin::ArraySwapInPlace => {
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
            Builtin::ArrayInsert => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(
                    vec![arr_a.clone(), Type::Prim(PrimType::I64), a.clone()],
                    Box::new(arr_a),
                );
                (ty, vec![a])
            }
            Builtin::ArrayRemove => {
                let a = self.fresh_ty(Constraint::Any);
                let arr_a = Type::Array(Box::new(a.clone()));
                let ty = Type::Func(
                    vec![arr_a.clone(), Type::Prim(PrimType::I64)],
                    Box::new(arr_a),
                );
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
