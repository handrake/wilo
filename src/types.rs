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

/// Recursive qualifier specification for any value, parameter, or return position.
///
/// For non-function types, `func` is `None`. For function types (including
/// higher-order functions), `qual` is `Qualifier::Shared` and `func` carries
/// the recursive parameter/return qualifier signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct QualSpec {
    pub qual: Qualifier,
    pub func: Option<Box<FuncQuals>>,
}

impl QualSpec {
    pub fn plain(qual: Qualifier) -> Self {
        Self { qual, func: None }
    }

    pub fn shared() -> Self {
        Self::plain(Qualifier::Shared)
    }

    pub fn func(fq: FuncQuals) -> Self {
        Self {
            qual: Qualifier::Shared,
            func: Some(Box::new(fq)),
        }
    }

    /// Returns `true` if a value with qualifier spec `self` can be safely used
    /// wherever `expected` is required (`self <: expected`).
    ///
    /// Base lattice: `Uniq <: Shared <: Read`.
    /// For function types, `FuncQuals` subtyping is checked recursively
    /// (contravariant in parameters, covariant in return), treating an absent
    /// `func` annotation on a function value as `FuncQuals::all_shared`.
    pub fn is_subtype_of(&self, expected: &QualSpec) -> bool {
        let qual_ok = match expected.qual {
            Qualifier::Read => true,
            Qualifier::Shared => self.qual != Qualifier::Read,
            Qualifier::Uniq => self.qual == Qualifier::Uniq,
        };
        if !qual_ok {
            return false;
        }
        match (&self.func, &expected.func) {
            (Some(a), Some(e)) => a.is_compatible_with(e),
            (Some(a), None) => a.is_compatible_with(&FuncQuals::all_shared(a.params.len())),
            (None, Some(e)) => FuncQuals::all_shared(e.params.len()).is_compatible_with(e),
            (None, None) => true,
        }
    }
}

/// Recursive qualifier signature for a function (`defn`, `letrec`, `fn`, or `Builtin`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FuncQuals {
    pub params: Vec<QualSpec>,
    pub ret: Box<QualSpec>,
}

impl FuncQuals {
    pub fn flat(params: Vec<Qualifier>, ret: Qualifier) -> Self {
        Self {
            params: params.into_iter().map(QualSpec::plain).collect(),
            ret: Box::new(QualSpec::plain(ret)),
        }
    }

    pub fn all_shared(arity: usize) -> Self {
        Self {
            params: vec![QualSpec::shared(); arity],
            ret: Box::new(QualSpec::shared()),
        }
    }

    /// Returns `true` if a function with qualifiers `self` can be safely used
    /// wherever a function with expected qualifiers `expected` is required.
    ///
    /// Subtyping lattice: `Uniq <: Shared <: Read` (contravariant in parameters,
    /// covariant in return), applied recursively to higher-order function signatures.
    pub fn is_compatible_with(&self, expected: &FuncQuals) -> bool {
        if self.params.len() != expected.params.len() {
            return false;
        }
        if expected.ret.qual == Qualifier::Read {
            return false;
        }
        let params_ok = self
            .params
            .iter()
            .zip(expected.params.iter())
            .all(|(actual_p, expected_p)| expected_p.is_subtype_of(actual_p));
        let ret_ok = self.ret.is_subtype_of(&expected.ret);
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

/// Encode a single Unicode scalar into a valid ASCII WAT identifier fragment
/// (`[a-zA-Z0-9_]+`). Max output length is 7 bytes (`u10ffff`).
fn sanitize_wat_char(ch: char) -> ([u8; 7], usize) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 7];
    let slice: &[u8] = match ch {
        'a'..='z' | 'A'..='Z' | '0'..='9' | '_' => {
            buf[0] = ch as u8;
            return (buf, 1);
        }
        '-' => {
            buf[0] = b'_';
            return (buf, 1);
        }
        '+' => b"add",
        '*' => b"mul",
        '/' => b"div",
        '%' => b"rem",
        '=' => b"eq",
        '!' => b"_bang",
        '?' => b"_q",
        '<' => b"lt",
        '>' => b"gt",
        _ => {
            buf[0] = b'u';
            let val = ch as u32;
            if val == 0 {
                buf[1] = b'0';
                return (buf, 2);
            }
            let mut rev = [0u8; 6];
            let mut n = 0;
            let mut v = val;
            while v != 0 {
                rev[n] = HEX[(v & 0x0f) as usize];
                v >>= 4;
                n += 1;
            }
            let mut i = 0;
            while i < n {
                buf[1 + i] = rev[n - 1 - i];
                i += 1;
            }
            return (buf, 1 + n);
        }
    };
    let mut i = 0;
    while i < slice.len() {
        buf[i] = slice[i];
        i += 1;
    }
    (buf, slice.len())
}

/// Sanitize an arbitrary Wilo identifier or type name into a valid, ASCII-only
/// WAT identifier fragment (`[a-zA-Z_][a-zA-Z0-9_]*`). Idempotent on its own output.
pub fn sanitize_wat_ident(name: &str) -> String {
    let needs_prefix = name.is_empty() || name.as_bytes()[0].is_ascii_digit();
    let mut out = String::with_capacity(name.len() + usize::from(needs_prefix));
    if needs_prefix {
        out.push('_');
    }
    for ch in name.chars() {
        let (enc, len) = sanitize_wat_char(ch);
        for &b in &enc[..len] {
            out.push(b as char);
        }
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

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    const ALL_PRIM_MASK: u16 = BIT_I32
        | BIT_I64
        | BIT_F32
        | BIT_F64
        | BIT_BOOL
        | BIT_CHAR
        | BIT_UNIT
        | BIT_STR
        | BIT_BYTES
        | BIT_BYTES_BUILDER;

    fn any_prim() -> PrimType {
        match kani::any::<u8>() {
            0 => PrimType::I32,
            1 => PrimType::I64,
            2 => PrimType::F32,
            3 => PrimType::F64,
            4 => PrimType::Bool,
            5 => PrimType::Char,
            6 => PrimType::Unit,
            7 => PrimType::Str,
            8 => PrimType::Bytes,
            9 => PrimType::BytesBuilder,
            _ => {
                kani::assume(false);
                unreachable!()
            }
        }
    }

    fn any_valid_constraint() -> Constraint {
        if kani::any::<bool>() {
            Constraint::Any
        } else {
            let mask: u16 = kani::any();
            kani::assume(mask != 0 && (mask & !ALL_PRIM_MASK) == 0);
            Constraint::Prims(mask)
        }
    }

    #[kani::proof]
    fn verify_constraint_intersect_lattice() {
        let a = any_valid_constraint();
        let b = any_valid_constraint();
        let c = any_valid_constraint();

        // Commutativity
        assert_eq!(a.intersect(b), b.intersect(a));

        // Idempotence
        assert_eq!(a.intersect(a), Some(a));

        // Identity with Any
        assert_eq!(Constraint::Any.intersect(a), Some(a));
        assert_eq!(a.intersect(Constraint::Any), Some(a));

        // Associativity
        let lhs = a.intersect(b).and_then(|ab| ab.intersect(c));
        let rhs = b.intersect(c).and_then(|bc| a.intersect(bc));
        assert_eq!(lhs, rhs);
    }

    #[kani::proof]
    fn verify_constraint_intersect_soundness() {
        let a = any_valid_constraint();
        let b = any_valid_constraint();
        let p = any_prim();

        match a.intersect(b) {
            Some(c) => {
                kani::cover!(true, "non-empty constraint intersection");
                assert_eq!(c.allows_prim(p), a.allows_prim(p) && b.allows_prim(p));
            }
            None => {
                kani::cover!(true, "disjoint constraint intersection");
                assert!(!(a.allows_prim(p) && b.allows_prim(p)));
            }
        }
    }

    #[kani::proof]
    fn verify_constraint_default_prim_sound() {
        let c = any_valid_constraint();
        if let Some(p) = c.default_prim() {
            kani::cover!(true, "constraint has default prim");
            assert!(c.allows_prim(p));
        } else {
            kani::cover!(true, "constraint has no default prim");
        }

        // Singleton masks always default to their sole primitive
        let p = any_prim();
        assert_eq!(Constraint::Prims(prim_bit(p)).default_prim(), Some(p));

        // Named numeric defaulting rules
        assert_eq!(Constraint::INT.default_prim(), Some(PrimType::I64));
        assert_eq!(Constraint::NUM.default_prim(), Some(PrimType::I64));
        assert_eq!(Constraint::FLOAT.default_prim(), Some(PrimType::F64));
        assert_eq!(Constraint::Any.default_prim(), None);
    }

    #[kani::proof]
    fn verify_constraint_hierarchy() {
        let p = any_prim();

        if Constraint::INT.allows_prim(p) {
            assert!(Constraint::NUM.allows_prim(p));
            assert!(Constraint::HASH.allows_prim(p));
        }
        if Constraint::FLOAT.allows_prim(p) {
            assert!(Constraint::NUM.allows_prim(p));
            assert!(!Constraint::HASH.allows_prim(p));
        }
        if Constraint::NUM.allows_prim(p) {
            assert!(Constraint::ORD.allows_prim(p));
        }
        if Constraint::ORD.allows_prim(p) {
            assert!(Constraint::EQ.allows_prim(p));
        }
        if Constraint::HASH.allows_prim(p) {
            assert!(Constraint::EQ.allows_prim(p));
        }
        assert!(Constraint::Any.allows_prim(p));

        assert!(!Constraint::EQ.allows_prim(PrimType::BytesBuilder));
        assert!(!Constraint::ORD.allows_prim(PrimType::BytesBuilder));
        assert!(!Constraint::HASH.allows_prim(PrimType::BytesBuilder));
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn verify_sanitize_wat_char_exhaustive() {
        let ch: char = kani::any();
        let (enc, len) = sanitize_wat_char(ch);

        assert!((1..=7).contains(&len));
        // Only ASCII digits produce a leading digit, justifying the leading-digit prefix check.
        assert_eq!(enc[0].is_ascii_digit(), ch.is_ascii_digit());

        let mut i = 0;
        while i < len {
            let b = enc[i];
            assert!(b.is_ascii_alphanumeric() || b == b'_');
            // Character-level idempotence implies full string idempotence for `sanitize_wat_ident`.
            let (re_enc, re_len) = sanitize_wat_char(b as char);
            assert_eq!(re_len, 1);
            assert_eq!(re_enc[0], b);
            i += 1;
        }

        kani::cover!(ch.is_ascii_digit(), "ASCII digit");
        kani::cover!(ch == '!', "named punctuation escape");
        kani::cover!(ch as u32 > 0xFFFF, "supplementary plane Unicode scalar");
    }
}
