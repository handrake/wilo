use std::fmt;

use crate::ast::PrimType;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TypeVarId(pub usize);

/// RFC-10 uniqueness qualifier on array/bytes values and parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Qualifier {
    #[default]
    Shared,
    Uniq,
    Read,
}

impl fmt::Display for Qualifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Qualifier::Shared => write!(f, "shared"),
            Qualifier::Uniq => write!(f, "uniq"),
            Qualifier::Read => write!(f, "read"),
        }
    }
}

/// Qualifier signature for a function (`defn`, `letrec`, `fn`, or `Builtin`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FuncQuals {
    pub params: Vec<Qualifier>,
    pub ret: Qualifier,
}

impl FuncQuals {
    pub fn all_shared(arity: usize) -> Self {
        Self {
            params: vec![Qualifier::Shared; arity],
            ret: Qualifier::Shared,
        }
    }

    /// Returns `true` if a function with qualifiers `self` can be safely used
    /// wherever a function with expected qualifiers `expected` is required.
    ///
    /// Subtyping lattice: `Uniq <: Shared <: Read` (contravariant in parameters,
    /// covariant in return).
    pub fn is_compatible_with(&self, expected: &FuncQuals) -> bool {
        if self.params.len() != expected.params.len() {
            return false;
        }
        let params_ok =
            self.params
                .iter()
                .zip(expected.params.iter())
                .all(|(&actual_p, &expected_p)| match actual_p {
                    Qualifier::Read => true,
                    Qualifier::Shared => expected_p != Qualifier::Read,
                    Qualifier::Uniq => expected_p == Qualifier::Uniq,
                });
        let ret_ok = match expected.ret {
            Qualifier::Shared => self.ret != Qualifier::Read,
            Qualifier::Uniq => self.ret == Qualifier::Uniq,
            Qualifier::Read => false,
        };
        params_ok && ret_ok
    }
}

const BIT_I32: u16 = 1 << 0;
const BIT_I64: u16 = 1 << 1;
const BIT_F32: u16 = 1 << 2;
const BIT_F64: u16 = 1 << 3;
const BIT_BOOL: u16 = 1 << 4;
const BIT_CHAR: u16 = 1 << 5;
const BIT_UNIT: u16 = 1 << 6;
const BIT_STR: u16 = 1 << 7;
const BIT_BYTES: u16 = 1 << 8;
const BIT_BYTES_BUILDER: u16 = 1 << 9;

const MASK_INT: u16 = BIT_I32 | BIT_I64;
const MASK_FLOAT: u16 = BIT_F32 | BIT_F64;
const MASK_NUM: u16 = MASK_INT | MASK_FLOAT;
const MASK_ORD: u16 = MASK_NUM | BIT_CHAR | BIT_STR | BIT_BYTES;
const MASK_EQ: u16 = MASK_ORD | BIT_BOOL | BIT_UNIT;
const MASK_HASH: u16 = MASK_INT | BIT_BOOL | BIT_CHAR | BIT_UNIT | BIT_STR | BIT_BYTES;

fn prim_bit(p: PrimType) -> u16 {
    match p {
        PrimType::I32 => BIT_I32,
        PrimType::I64 => BIT_I64,
        PrimType::F32 => BIT_F32,
        PrimType::F64 => BIT_F64,
        PrimType::Bool => BIT_BOOL,
        PrimType::Char => BIT_CHAR,
        PrimType::Unit => BIT_UNIT,
        PrimType::Str => BIT_STR,
        PrimType::Bytes => BIT_BYTES,
        PrimType::BytesBuilder => BIT_BYTES_BUILDER,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Constraint {
    Any,
    Prims(u16),
}

impl Constraint {
    pub const INT: Constraint = Constraint::Prims(MASK_INT);
    pub const FLOAT: Constraint = Constraint::Prims(MASK_FLOAT);
    pub const NUM: Constraint = Constraint::Prims(MASK_NUM);
    pub const ORD: Constraint = Constraint::Prims(MASK_ORD);
    pub const EQ: Constraint = Constraint::Prims(MASK_EQ);
    pub const HASH: Constraint = Constraint::Prims(MASK_HASH);

    pub fn intersect(self, other: Constraint) -> Option<Constraint> {
        match (self, other) {
            (Constraint::Any, c) | (c, Constraint::Any) => Some(c),
            (Constraint::Prims(a), Constraint::Prims(b)) => {
                let m = a & b;
                if m == 0 {
                    None
                } else {
                    Some(Constraint::Prims(m))
                }
            }
        }
    }

    pub fn allows_prim(self, p: PrimType) -> bool {
        match self {
            Constraint::Any => true,
            Constraint::Prims(m) => (m & prim_bit(p)) != 0,
        }
    }

    pub fn allows_non_prim(self) -> bool {
        matches!(self, Constraint::Any)
    }

    /// Default an unconstrained numeric type variable at monomorphization time.
    pub fn default_prim(self) -> Option<PrimType> {
        let Constraint::Prims(m) = self else {
            return None;
        };
        if m == BIT_I32 {
            return Some(PrimType::I32);
        }
        if m == BIT_I64 {
            return Some(PrimType::I64);
        }
        if m == BIT_F32 {
            return Some(PrimType::F32);
        }
        if m == BIT_F64 {
            return Some(PrimType::F64);
        }
        if m == BIT_BOOL {
            return Some(PrimType::Bool);
        }
        if m == BIT_CHAR {
            return Some(PrimType::Char);
        }
        if m == BIT_UNIT {
            return Some(PrimType::Unit);
        }
        if m == BIT_STR {
            return Some(PrimType::Str);
        }
        if m == BIT_BYTES {
            return Some(PrimType::Bytes);
        }
        if m == BIT_BYTES_BUILDER {
            return Some(PrimType::BytesBuilder);
        }
        if m == MASK_INT || m == MASK_NUM {
            return Some(PrimType::I64);
        }
        if m == MASK_FLOAT {
            return Some(PrimType::F64);
        }
        None
    }
}

impl fmt::Display for Constraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Constraint::Any => write!(f, "Any"),
            Constraint::Prims(MASK_INT) => write!(f, "Int"),
            Constraint::Prims(MASK_FLOAT) => write!(f, "Float"),
            Constraint::Prims(MASK_NUM) => write!(f, "Num"),
            Constraint::Prims(MASK_ORD) => write!(f, "Ord"),
            Constraint::Prims(MASK_EQ) => write!(f, "Eq"),
            Constraint::Prims(MASK_HASH) => write!(f, "Hash"),
            Constraint::Prims(m) => {
                let mut names = Vec::new();
                for p in [
                    PrimType::I32,
                    PrimType::I64,
                    PrimType::F32,
                    PrimType::F64,
                    PrimType::Bool,
                    PrimType::Char,
                    PrimType::Unit,
                    PrimType::Str,
                    PrimType::Bytes,
                    PrimType::BytesBuilder,
                ] {
                    if (m & prim_bit(p)) != 0 {
                        names.push(p.as_str());
                    }
                }
                write!(f, "{}", names.join("|"))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Prim(PrimType),
    Func(Vec<Type>, Box<Type>),
    Tuple(Vec<Type>),
    Array(Box<Type>),
    Named(String, Vec<Type>),
    Var(TypeVarId),
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Prim(p) => write!(f, "{}", p.as_str()),
            Type::Func(params, ret) => {
                write!(f, "(fn [")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, " ")?;
                    }
                    write!(f, "{p}")?;
                }
                write!(f, "] {ret})")
            }
            Type::Tuple(elems) => {
                write!(f, "(tuple")?;
                for e in elems {
                    write!(f, " {e}")?;
                }
                write!(f, ")")
            }
            Type::Array(elem) => write!(f, "(array {elem})"),
            Type::Named(name, args) => {
                if args.is_empty() {
                    write!(f, "{name}")
                } else {
                    write!(f, "({name}")?;
                    for a in args {
                        write!(f, " {a}")?;
                    }
                    write!(f, ")")
                }
            }
            Type::Var(id) => write!(f, "'t{}", id.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scheme {
    pub quantified: Vec<(TypeVarId, Constraint)>,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ConcreteType {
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
    Func(Vec<ConcreteType>, Box<ConcreteType>),
    Tuple(Vec<ConcreteType>),
    Array(Box<ConcreteType>),
    Named(String, Vec<ConcreteType>),
}

impl ConcreteType {
    pub fn from_prim(p: PrimType) -> Self {
        match p {
            PrimType::I32 => ConcreteType::I32,
            PrimType::I64 => ConcreteType::I64,
            PrimType::F32 => ConcreteType::F32,
            PrimType::F64 => ConcreteType::F64,
            PrimType::Bool => ConcreteType::Bool,
            PrimType::Char => ConcreteType::Char,
            PrimType::Unit => ConcreteType::Unit,
            PrimType::Str => ConcreteType::Str,
            PrimType::Bytes => ConcreteType::Bytes,
            PrimType::BytesBuilder => ConcreteType::BytesBuilder,
        }
    }

    pub fn is_unit(&self) -> bool {
        matches!(self, ConcreteType::Unit)
    }

    pub fn mangle(&self) -> String {
        match self {
            ConcreteType::I32 => "i32".into(),
            ConcreteType::I64 => "i64".into(),
            ConcreteType::F32 => "f32".into(),
            ConcreteType::F64 => "f64".into(),
            ConcreteType::Bool => "bool".into(),
            ConcreteType::Char => "char".into(),
            ConcreteType::Unit => "unit".into(),
            ConcreteType::Str => "str".into(),
            ConcreteType::Bytes => "bytes".into(),
            ConcreteType::BytesBuilder => "bytes_builder".into(),
            ConcreteType::Func(params, ret) => {
                let mut s = String::from("fn_");
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        s.push('_');
                    }
                    s.push_str(&p.mangle());
                }
                s.push_str("_to_");
                s.push_str(&ret.mangle());
                s
            }
            ConcreteType::Tuple(elems) => {
                let mut s = String::from("tup");
                for e in elems {
                    s.push('_');
                    s.push_str(&e.mangle());
                }
                s
            }
            ConcreteType::Array(elem) => format!("arr_{}", elem.mangle()),
            ConcreteType::Named(name, args) => {
                let mut s = sanitize_wat_ident(name);
                for a in args {
                    s.push('_');
                    s.push_str(&a.mangle());
                }
                s
            }
        }
    }
}

/// Sanitize an arbitrary Wilo identifier or type name into a valid, ASCII-only
/// WAT identifier fragment (`[a-zA-Z_][a-zA-Z0-9_]*`). Idempotent on its own output.
pub fn sanitize_wat_ident(name: &str) -> String {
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

impl fmt::Display for ConcreteType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConcreteType::I32 => write!(f, "i32"),
            ConcreteType::I64 => write!(f, "i64"),
            ConcreteType::F32 => write!(f, "f32"),
            ConcreteType::F64 => write!(f, "f64"),
            ConcreteType::Bool => write!(f, "bool"),
            ConcreteType::Char => write!(f, "char"),
            ConcreteType::Unit => write!(f, "unit"),
            ConcreteType::Str => write!(f, "str"),
            ConcreteType::Bytes => write!(f, "bytes"),
            ConcreteType::BytesBuilder => write!(f, "bytes-builder"),
            ConcreteType::Func(params, ret) => {
                write!(f, "(fn [")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, " ")?;
                    }
                    write!(f, "{p}")?;
                }
                write!(f, "] {ret})")
            }
            ConcreteType::Tuple(elems) => {
                write!(f, "(tuple")?;
                for e in elems {
                    write!(f, " {e}")?;
                }
                write!(f, ")")
            }
            ConcreteType::Array(elem) => write!(f, "(array {elem})"),
            ConcreteType::Named(name, args) => {
                if args.is_empty() {
                    write!(f, "{name}")
                } else {
                    write!(f, "({name}")?;
                    for a in args {
                        write!(f, " {a}")?;
                    }
                    write!(f, ")")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constraint_intersection_lattice() {
        assert_eq!(
            Constraint::Any.intersect(Constraint::NUM),
            Some(Constraint::NUM)
        );
        assert_eq!(
            Constraint::NUM.intersect(Constraint::INT),
            Some(Constraint::INT)
        );
        assert_eq!(
            Constraint::NUM.intersect(Constraint::FLOAT),
            Some(Constraint::FLOAT)
        );
        assert_eq!(
            Constraint::ORD.intersect(Constraint::NUM),
            Some(Constraint::NUM)
        );
        assert_eq!(
            Constraint::ORD.intersect(Constraint::FLOAT),
            Some(Constraint::FLOAT)
        );
        assert_eq!(
            Constraint::EQ.intersect(Constraint::ORD),
            Some(Constraint::ORD)
        );
        assert_eq!(Constraint::INT.intersect(Constraint::FLOAT), None);
        assert_eq!(
            Constraint::HASH.intersect(Constraint::EQ),
            Some(Constraint::HASH)
        );
        assert_eq!(
            Constraint::HASH.intersect(Constraint::INT),
            Some(Constraint::INT)
        );
        assert_eq!(
            Constraint::HASH.intersect(Constraint::NUM),
            Some(Constraint::INT)
        );
        assert_eq!(Constraint::HASH.intersect(Constraint::FLOAT), None);
        assert_eq!(Constraint::HASH.to_string(), "Hash");
    }

    #[test]
    fn constraint_membership_and_defaulting() {
        assert!(Constraint::INT.allows_prim(PrimType::I32));
        assert!(Constraint::INT.allows_prim(PrimType::I64));
        assert!(!Constraint::INT.allows_prim(PrimType::F64));
        assert!(Constraint::ORD.allows_prim(PrimType::Char));
        assert!(!Constraint::ORD.allows_prim(PrimType::Bool));
        assert!(Constraint::EQ.allows_prim(PrimType::Bool));
        assert!(Constraint::EQ.allows_prim(PrimType::Unit));
        assert!(Constraint::ORD.allows_prim(PrimType::Bytes));
        assert!(Constraint::EQ.allows_prim(PrimType::Bytes));
        assert!(!Constraint::NUM.allows_prim(PrimType::Bytes));
        assert!(Constraint::Any.allows_prim(PrimType::BytesBuilder));
        assert!(!Constraint::EQ.allows_prim(PrimType::BytesBuilder));
        assert!(!Constraint::ORD.allows_prim(PrimType::BytesBuilder));
        assert!(Constraint::HASH.allows_prim(PrimType::I32));
        assert!(Constraint::HASH.allows_prim(PrimType::I64));
        assert!(Constraint::HASH.allows_prim(PrimType::Bool));
        assert!(Constraint::HASH.allows_prim(PrimType::Char));
        assert!(Constraint::HASH.allows_prim(PrimType::Unit));
        assert!(Constraint::HASH.allows_prim(PrimType::Str));
        assert!(Constraint::HASH.allows_prim(PrimType::Bytes));
        assert!(!Constraint::HASH.allows_prim(PrimType::F32));
        assert!(!Constraint::HASH.allows_prim(PrimType::F64));
        assert!(!Constraint::HASH.allows_prim(PrimType::BytesBuilder));
        assert!(!Constraint::HASH.allows_non_prim());
        assert_eq!(Constraint::HASH.default_prim(), None);
        assert!(Constraint::Any.allows_non_prim());
        assert!(!Constraint::EQ.allows_non_prim());

        assert_eq!(Constraint::INT.default_prim(), Some(PrimType::I64));
        assert_eq!(Constraint::NUM.default_prim(), Some(PrimType::I64));
        assert_eq!(Constraint::FLOAT.default_prim(), Some(PrimType::F64));
        assert_eq!(Constraint::ORD.default_prim(), None);
        assert_eq!(Constraint::EQ.default_prim(), None);
        assert_eq!(Constraint::Any.default_prim(), None);
    }

    #[test]
    fn sanitize_wat_ident_handles_unicode_and_punctuation() {
        let cases = ["쌍", "Maybe?", "foo-bar!", "123", "", "a.b@c:d", "even?"];
        for raw in cases {
            let s = sanitize_wat_ident(raw);
            assert!(!s.is_empty());
            assert!(!s.as_bytes()[0].is_ascii_digit());
            assert!(
                s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "non-WAT char in sanitized `{raw}` -> `{s}`"
            );
            assert_eq!(sanitize_wat_ident(&s), s, "must be idempotent for `{raw}`");
        }
        assert_eq!(sanitize_wat_ident("쌍"), "uc30d");
        assert_eq!(sanitize_wat_ident("Maybe?"), "Maybe_q");
    }

    #[test]
    fn mangle_sanitizes_custom_type_names() {
        let pair = ConcreteType::Named("쌍".into(), vec![]);
        let opt = ConcreteType::Named("옵션?".into(), vec![pair.clone()]);
        let fn_ty = ConcreteType::Func(vec![opt.clone()], Box::new(pair));

        for ty in [&opt, &fn_ty] {
            let mangled = ty.mangle();
            assert!(
                mangled
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "invalid WAT char in mangled `{mangled}`"
            );
        }
    }
}
