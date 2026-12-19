use crate::ast::{
    AdtDef, Contract, DefSpec, Defn, EffectAnnotation, EnsuresClause, Expr, FieldAccess,
    InvariantClause, LetBinding, LetRecBinding, MatchArm, Param, Pattern, PrimType, Program,
    RecordDef, RecordField, TypeExpr, VariantDef,
};
use crate::lexer::Token;
use crate::macro_expand;
use crate::sexpr::{self, SExpr};
use crate::span::{CompileError, Span, Spanned};

pub fn parse(source: &str) -> Result<Program, CompileError> {
    let forms = sexpr::read(source)?;
    let expanded = macro_expand::expand(&forms)?;
    parse_sexprs(&expanded, source.len())
}

pub fn parse_sexprs(forms: &[SExpr], source_len: usize) -> Result<Program, CompileError> {
    let tokens = sexpr::flatten_to_tokens(forms);
    let mut parser = Parser {
        tokens,
        pos: 0,
        source_len,
    };
    parser.parse_program()
}

struct Parser {
    tokens: Vec<Spanned<Token>>,
    pos: usize,
    source_len: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Spanned<Token>> {
        self.tokens.get(self.pos)
    }

    fn peek_kind(&self) -> Option<&Token> {
        self.peek().map(|t| &t.node)
    }

    fn next(&mut self) -> Option<Spanned<Token>> {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(tok)
        } else {
            None
        }
    }

    fn eof_span(&self) -> Span {
        Span::new(self.source_len, self.source_len)
    }

    fn expect_ident(&mut self, what: &str) -> Result<(String, Span), CompileError> {
        match self.next() {
            Some(Spanned {
                node: Token::Ident(s),
                span,
            }) => Ok((s, span)),
            Some(other) => Err(CompileError::new(
                "parse",
                format!("expected {what}, found {:?}", other.node),
                other.span,
            )),
            None => Err(CompileError::new(
                "parse",
                format!("expected {what}, found end of input"),
                self.eof_span(),
            )),
        }
    }

    fn expect_token(&mut self, expected: Token, desc: &str) -> Result<Span, CompileError> {
        match self.next() {
            Some(Spanned { node, span }) if node == expected => Ok(span),
            Some(other) => Err(CompileError::new(
                "parse",
                format!("expected {desc}, found {:?}", other.node),
                other.span,
            )),
            None => Err(CompileError::new(
                "parse",
                format!("expected {desc}, found end of input"),
                self.eof_span(),
            )),
        }
    }

    fn parse_program(&mut self) -> Result<Program, CompileError> {
        let mut records = Vec::new();
        let mut adts = Vec::new();
        let mut defns = Vec::new();
        let mut specs = Vec::new();
        while self.peek().is_some() {
            let open = self.expect_token(
                Token::LParen,
                "`(` to start top-level `defn`, `defspec`, `defrecord`, or `deftype`",
            )?;
            let (kw, kw_span) =
                self.expect_ident("`defn`, `defspec`, `defrecord`, or `deftype`")?;
            match kw.as_str() {
                "defn" => defns.push(self.parse_defn_rest(open)?),
                "defspec" => specs.push(self.parse_defspec_rest(open)?),
                "defrecord" => records.push(self.parse_defrecord_rest(open)?),
                "deftype" => adts.push(self.parse_deftype_rest(open)?),
                _ => {
                    return Err(CompileError::new(
                        "parse",
                        format!(
                            "expected top-level `defn`, `defspec`, `defrecord`, or `deftype`, found `{kw}`"
                        ),
                        kw_span,
                    ));
                }
            }
        }
        Ok(Program {
            records,
            adts,
            defns,
            specs,
        })
    }

    fn parse_defspec_rest(&mut self, open: Span) -> Result<DefSpec, CompileError> {
        let (name, _) = self.expect_ident("spec function name")?;
        let params = self.parse_params()?;
        let Some(ret_ty) = self.parse_optional_ret_ty()? else {
            return Err(CompileError::new(
                "parse",
                format!("`defspec {name}` requires an explicit `-> RetType` annotation"),
                open,
            ));
        };
        let mut body = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            body.push(self.parse_expr()?);
        }
        if body.is_empty() {
            return Err(CompileError::new(
                "parse",
                format!("`defspec {name}` requires at least one body expression"),
                open,
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close `defspec`")?;
        Ok(DefSpec {
            name,
            params,
            ret_ty,
            body,
            span: open.merge(close),
        })
    }

    fn parse_defn_rest(&mut self, open: Span) -> Result<Defn, CompileError> {
        let mut effect: Option<EffectAnnotation> = None;
        while matches!(self.peek_kind(), Some(Token::Caret)) {
            let caret_span = self.next().unwrap().span;
            let (tag, tag_span) = self.expect_ident("`pure` or `total` effect annotation")?;
            let ann = match tag.as_str() {
                "pure" => EffectAnnotation::Pure,
                "total" => EffectAnnotation::Total,
                _ => {
                    return Err(CompileError::new(
                        "parse",
                        format!("unknown `defn` modifier `^{tag}`; expected `^pure` or `^total`"),
                        caret_span.merge(tag_span),
                    ));
                }
            };
            if effect.is_some() {
                return Err(CompileError::new(
                    "parse",
                    "duplicate effect annotation on `defn` (`^total` already implies `^pure`)",
                    caret_span.merge(tag_span),
                ));
            }
            effect = Some(ann);
        }
        let (name, _) = self.expect_ident("function name")?;
        let params = self.parse_params()?;
        let ret_ty = self.parse_optional_ret_ty()?;
        let contract = self.parse_contract_clauses()?;
        let mut body = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            body.push(self.parse_expr()?);
        }
        if body.is_empty() {
            return Err(CompileError::new(
                "parse",
                format!("`defn {name}` requires at least one body expression"),
                open,
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close `defn`")?;
        Ok(Defn {
            name,
            effect,
            params,
            ret_ty,
            contract,
            body,
            span: open.merge(close),
        })
    }

    fn peek_is_contract_clause(&self) -> Option<&'static str> {
        if !matches!(
            self.tokens.get(self.pos).map(|t| &t.node),
            Some(Token::LParen)
        ) {
            return None;
        }
        match self.tokens.get(self.pos + 1).map(|t| &t.node) {
            Some(Token::Ident(s)) if s == "requires" => Some("requires"),
            Some(Token::Ident(s)) if s == "ensures" => Some("ensures"),
            _ => None,
        }
    }

    fn parse_contract_clauses(&mut self) -> Result<Contract, CompileError> {
        let mut contract = Contract::default();
        while let Some(kind) = self.peek_is_contract_clause() {
            let open = self.expect_token(Token::LParen, "`(` to start contract clause")?;
            let (_, kw_span) = self.expect_ident("contract clause head")?;
            match kind {
                "requires" => {
                    let mut exprs = Vec::new();
                    while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
                        exprs.push(self.parse_expr()?);
                    }
                    if exprs.is_empty() {
                        return Err(CompileError::new(
                            "parse",
                            "`requires` clause requires at least one boolean expression",
                            open.merge(kw_span),
                        ));
                    }
                    self.expect_token(Token::RParen, "`)` to close `requires`")?;
                    contract.requires.extend(exprs);
                }
                "ensures" => {
                    let ret_binder = if matches!(self.peek_kind(), Some(Token::LBracket)) {
                        let b_open = self.next().unwrap().span;
                        let (bname, bspan) =
                            self.expect_ident("return binder name in `ensures`")?;
                        if !matches!(self.peek_kind(), Some(Token::RBracket)) {
                            let sp = self.peek().map_or(self.eof_span(), |t| t.span);
                            return Err(CompileError::new(
                                "parse",
                                "`ensures` binder vector must contain exactly one identifier",
                                b_open.merge(sp),
                            ));
                        }
                        self.expect_token(Token::RBracket, "`]` to close `ensures` binder")?;
                        Some((bname, bspan))
                    } else {
                        None
                    };
                    let mut exprs = Vec::new();
                    while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
                        exprs.push(self.parse_expr()?);
                    }
                    if exprs.is_empty() {
                        return Err(CompileError::new(
                            "parse",
                            "`ensures` clause requires at least one boolean expression",
                            open.merge(kw_span),
                        ));
                    }
                    let close = self.expect_token(Token::RParen, "`)` to close `ensures`")?;
                    contract.ensures.push(EnsuresClause {
                        ret_binder,
                        exprs,
                        span: open.merge(close),
                    });
                }
                _ => unreachable!(),
            }
        }
        Ok(contract)
    }

    fn parse_defrecord_rest(&mut self, open: Span) -> Result<RecordDef, CompileError> {
        let (name, _) = self.expect_ident("record name")?;

        // Check if there are two `[...]` blocks: `[type-params] [^T field ...]`
        // vs a single `[^T field ...]`.
        let saved = self.pos;
        let has_type_params = self.peek_has_second_bracket();
        self.pos = saved;

        let type_params = if has_type_params {
            self.parse_type_params()?
        } else {
            Vec::new()
        };

        let fields = self.parse_record_fields()?;
        let mut invariants = Vec::new();
        while self.peek_is_invariant_clause() {
            invariants.push(self.parse_invariant_clause(None)?);
        }
        let close = self.expect_token(Token::RParen, "`)` to close `defrecord`")?;
        Ok(RecordDef {
            name,
            type_params,
            fields,
            invariants,
            span: open.merge(close),
        })
    }

    fn peek_is_invariant_clause(&self) -> bool {
        matches!(
            self.tokens.get(self.pos).map(|t| &t.node),
            Some(Token::LParen)
        ) && matches!(
            self.tokens.get(self.pos + 1).map(|t| &t.node),
            Some(Token::Ident(s)) if s == "invariant"
        )
    }

    /// Parses `(invariant expr+)` (when `expected_binders == None`, for `defrecord`)
    /// or `(invariant [b1 ... bk] expr+)` (when `expected_binders == Some(k)`).
    fn parse_invariant_clause(
        &mut self,
        expected_binders: Option<usize>,
    ) -> Result<InvariantClause, CompileError> {
        let open = self.expect_token(Token::LParen, "`(` to start `invariant`")?;
        let (_, kw_span) = self.expect_ident("`invariant`")?;
        let binders = if let Some(expected) = expected_binders {
            let b_open = self.expect_token(Token::LBracket, "`[` for `invariant` binder vector")?;
            let mut bs = Vec::new();
            let mut seen = std::collections::HashSet::new();
            while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
                let (bname, bspan) = self.expect_ident("binder name in `invariant`")?;
                if bname != "_" && !seen.insert(bname.clone()) {
                    return Err(CompileError::new(
                        "parse",
                        format!("duplicate binder `{bname}` in `invariant`"),
                        bspan,
                    ));
                }
                bs.push((bname, bspan));
            }
            let b_close = self.expect_token(Token::RBracket, "`]` to close `invariant` binders")?;
            if bs.len() != expected {
                return Err(CompileError::new(
                    "parse",
                    format!(
                        "`invariant` expects {expected} binder(s), found {}",
                        bs.len()
                    ),
                    b_open.merge(b_close),
                ));
            }
            bs
        } else {
            if matches!(self.peek_kind(), Some(Token::LBracket)) {
                let sp = self.peek().unwrap().span;
                return Err(CompileError::new(
                    "parse",
                    "`defrecord` invariants reference field names directly and do not take a `[...]` binder vector",
                    sp,
                ));
            }
            Vec::new()
        };

        let mut exprs = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            exprs.push(self.parse_expr()?);
        }
        if exprs.is_empty() {
            return Err(CompileError::new(
                "parse",
                "`invariant` clause requires at least one boolean expression",
                open.merge(kw_span),
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close `invariant`")?;
        Ok(InvariantClause {
            binders,
            exprs,
            span: open.merge(close),
        })
    }

    /// Look ahead past a `[...]` group to see if another `[` immediately follows.
    fn peek_has_second_bracket(&self) -> bool {
        if !matches!(
            self.tokens.get(self.pos).map(|t| &t.node),
            Some(Token::LBracket)
        ) {
            return false;
        }
        let mut idx = self.pos + 1;
        let mut depth = 1usize;
        while idx < self.tokens.len() && depth > 0 {
            match self.tokens[idx].node {
                Token::LBracket => depth += 1,
                Token::RBracket => depth -= 1,
                _ => {}
            }
            idx += 1;
        }
        matches!(self.tokens.get(idx).map(|t| &t.node), Some(Token::LBracket))
    }

    fn parse_type_params(&mut self) -> Result<Vec<(String, Span)>, CompileError> {
        self.expect_token(Token::LBracket, "`[` for type parameters")?;
        let mut params = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
            let (name, span) = self.expect_ident("type parameter name")?;
            params.push((name, span));
        }
        self.expect_token(Token::RBracket, "`]` to close type parameters")?;
        Ok(params)
    }

    fn parse_maybe_ghost_type_expr(&mut self) -> Result<(TypeExpr, bool), CompileError> {
        if matches!(
            self.tokens.get(self.pos).map(|t| &t.node),
            Some(Token::LParen)
        ) && matches!(
            self.tokens.get(self.pos + 1).map(|t| &t.node),
            Some(Token::Ident(s)) if s == "ghost"
        ) {
            self.next(); // (
            self.next(); // ghost
            let inner = self.parse_type_expr()?;
            self.expect_token(Token::RParen, "`)` to close `(ghost T)` type annotation")?;
            Ok((inner, true))
        } else {
            Ok((self.parse_type_expr()?, false))
        }
    }

    fn parse_record_fields(&mut self) -> Result<Vec<RecordField>, CompileError> {
        self.expect_token(Token::LBracket, "`[` for record fields")?;
        let mut fields = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
            let caret = self.expect_token(Token::Caret, "`^Type` annotation for record field")?;
            let (ty, is_ghost) = self.parse_maybe_ghost_type_expr()?;
            let (name, name_span) = self.expect_ident("record field name")?;
            fields.push(RecordField {
                name,
                ty,
                is_ghost,
                span: caret.merge(name_span),
            });
        }
        self.expect_token(Token::RBracket, "`]` to close record fields")?;
        Ok(fields)
    }

    fn parse_deftype_rest(&mut self, open: Span) -> Result<AdtDef, CompileError> {
        let (name, _) = self.expect_ident("ADT name")?;
        let type_params = if matches!(self.peek_kind(), Some(Token::LBracket)) {
            self.parse_type_params()?
        } else {
            Vec::new()
        };

        let mut variants = Vec::new();
        let mut invariants = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            if self.peek_is_invariant_clause() {
                invariants.push(self.parse_invariant_clause(Some(1))?);
                continue;
            }
            let v_open = self.expect_token(Token::LParen, "`(` to start variant")?;
            let (vname, _) = self.expect_ident("variant constructor name")?;
            let mut vfields = Vec::new();
            let mut ghost_fields = Vec::new();
            let mut v_invariant: Option<InvariantClause> = None;
            while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
                if self.peek_is_invariant_clause() {
                    if v_invariant.is_some() {
                        let sp = self.peek().unwrap().span;
                        return Err(CompileError::new(
                            "parse",
                            format!("duplicate `invariant` clause on variant `{vname}`"),
                            sp,
                        ));
                    }
                    v_invariant = Some(self.parse_invariant_clause(Some(vfields.len()))?);
                    continue;
                }
                if v_invariant.is_some() {
                    let sp = self.peek().unwrap().span;
                    return Err(CompileError::new(
                        "parse",
                        format!("variant `{vname}` `invariant` must be trailing after all fields"),
                        sp,
                    ));
                }
                if matches!(self.peek_kind(), Some(Token::Caret)) {
                    let caret = self.next().unwrap().span;
                    let (ty, is_ghost) = self.parse_maybe_ghost_type_expr()?;
                    if !is_ghost {
                        return Err(CompileError::new(
                            "parse",
                            "unexpected `^` in variant field; use `^(ghost T)` for ghost fields or plain `T` for runtime fields",
                            caret,
                        ));
                    }
                    vfields.push(ty);
                    ghost_fields.push(true);
                } else {
                    let (ty, is_ghost) = self.parse_maybe_ghost_type_expr()?;
                    vfields.push(ty);
                    ghost_fields.push(is_ghost);
                }
            }
            let v_close = self.expect_token(Token::RParen, "`)` to close variant")?;
            variants.push(VariantDef {
                name: vname,
                fields: vfields,
                ghost_fields,
                invariant: v_invariant,
                span: v_open.merge(v_close),
            });
        }
        if variants.is_empty() {
            return Err(CompileError::new(
                "parse",
                format!("`deftype {name}` requires at least one variant"),
                open,
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close `deftype`")?;
        Ok(AdtDef {
            name,
            type_params,
            variants,
            invariants,
            span: open.merge(close),
        })
    }

    fn parse_params(&mut self) -> Result<Vec<Param>, CompileError> {
        self.expect_token(Token::LBracket, "`[` for parameter list")?;
        let mut params = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
            let (ty, is_ghost, ty_start) = if matches!(self.peek_kind(), Some(Token::Caret)) {
                let caret = self.next().unwrap().span;
                let (t, ghost) = self.parse_maybe_ghost_type_expr()?;
                (Some(t), ghost, Some(caret))
            } else {
                (None, false, None)
            };
            let (name, name_span) = self.expect_ident("parameter name")?;
            let span = ty_start.map_or(name_span, |s| s.merge(name_span));
            params.push(Param {
                name,
                ty,
                is_ghost,
                span,
            });
        }
        self.expect_token(Token::RBracket, "`]` to close parameter list")?;
        Ok(params)
    }

    fn parse_optional_ret_ty(&mut self) -> Result<Option<TypeExpr>, CompileError> {
        if matches!(self.peek_kind(), Some(Token::Ident(s)) if s == "->") {
            self.next();
            Ok(Some(self.parse_type_expr()?))
        } else {
            Ok(None)
        }
    }

    fn parse_type_expr(&mut self) -> Result<TypeExpr, CompileError> {
        match self.next() {
            Some(Spanned {
                node: Token::Ident(name),
                span,
            }) => {
                let prim = match name.as_str() {
                    "i32" => Some(PrimType::I32),
                    "i64" => Some(PrimType::I64),
                    "f32" => Some(PrimType::F32),
                    "f64" => Some(PrimType::F64),
                    "bool" => Some(PrimType::Bool),
                    "char" => Some(PrimType::Char),
                    "unit" => Some(PrimType::Unit),
                    "str" => Some(PrimType::Str),
                    "bytes" => Some(PrimType::Bytes),
                    "bytes-builder" => Some(PrimType::BytesBuilder),
                    "int" => Some(PrimType::SpecInt),
                    _ => None,
                };
                if let Some(p) = prim {
                    Ok(TypeExpr::Prim(p))
                } else {
                    Ok(TypeExpr::Named(name, vec![], span))
                }
            }
            Some(Spanned {
                node: Token::LParen,
                span: open,
            }) => {
                let (head, head_span) = self.expect_ident("type constructor")?;
                match head.as_str() {
                    "fn" => {
                        self.expect_token(Token::LBracket, "`[` in function type")?;
                        let mut params = Vec::new();
                        while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
                            params.push(self.parse_type_expr()?);
                        }
                        self.expect_token(Token::RBracket, "`]` in function type")?;
                        let ret = self.parse_type_expr()?;
                        self.expect_token(Token::RParen, "`)` in function type")?;
                        Ok(TypeExpr::Func(params, Box::new(ret)))
                    }
                    "tuple" => {
                        let mut elems = Vec::new();
                        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
                            elems.push(self.parse_type_expr()?);
                        }
                        let close = self.expect_token(Token::RParen, "`)` in tuple type")?;
                        if elems.len() < 2 {
                            return Err(CompileError::new(
                                "parse",
                                "tuple type requires at least 2 element types",
                                open.merge(close),
                            ));
                        }
                        Ok(TypeExpr::Tuple(elems))
                    }
                    "array" => {
                        let mut args = Vec::new();
                        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
                            args.push(self.parse_type_expr()?);
                        }
                        let close = self.expect_token(Token::RParen, "`)` in array type")?;
                        if args.len() != 1 {
                            return Err(CompileError::new(
                                "parse",
                                format!(
                                    "`array` type expects exactly 1 element type, found {}",
                                    args.len()
                                ),
                                open.merge(close),
                            ));
                        }
                        Ok(TypeExpr::Array(Box::new(args.pop().unwrap())))
                    }
                    _ => {
                        let mut args = Vec::new();
                        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
                            args.push(self.parse_type_expr()?);
                        }
                        let close = self.expect_token(Token::RParen, "`)` in type application")?;
                        if args.is_empty() {
                            return Err(CompileError::new(
                                "parse",
                                format!(
                                    "type application `({head})` has no arguments; write `{head}` directly"
                                ),
                                head_span.merge(close),
                            ));
                        }
                        Ok(TypeExpr::Named(head, args, open.merge(close)))
                    }
                }
            }
            Some(other) => Err(CompileError::new(
                "parse",
                format!("expected type expression, found {:?}", other.node),
                other.span,
            )),
            None => Err(CompileError::new(
                "parse",
                "expected type expression, found end of input",
                self.eof_span(),
            )),
        }
    }

    fn parse_expr(&mut self) -> Result<Spanned<Expr>, CompileError> {
        let tok = self.next().ok_or_else(|| {
            CompileError::new("parse", "unexpected end of input", self.eof_span())
        })?;

        match tok.node {
            Token::Int(v, w) => Ok(Spanned::new(Expr::IntLit(v, w), tok.span)),
            Token::Float(v, w) => Ok(Spanned::new(Expr::FloatLit(v, w), tok.span)),
            Token::Char(c) => Ok(Spanned::new(Expr::CharLit(c), tok.span)),
            Token::Str(s) => Ok(Spanned::new(Expr::StrLit(s), tok.span)),
            Token::Ident(s) => match s.as_str() {
                "true" => Ok(Spanned::new(Expr::BoolLit(true), tok.span)),
                "false" => Ok(Spanned::new(Expr::BoolLit(false), tok.span)),
                "nil" => Ok(Spanned::new(Expr::NilLit, tok.span)),
                _ => Ok(Spanned::new(Expr::Var(s), tok.span)),
            },
            Token::LParen => self.parse_list_expr(tok.span),
            other => Err(CompileError::new(
                "parse",
                format!("unexpected token `{other:?}` in expression"),
                tok.span,
            )),
        }
    }

    fn parse_list_expr(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        // Check for special forms by peeking the head identifier
        if let Some(Token::Ident(head)) = self.peek_kind().cloned() {
            match head.as_str() {
                "let" => {
                    self.next();
                    return self.parse_let(open);
                }
                "letrec" => {
                    self.next();
                    return self.parse_letrec(open);
                }
                "array" => {
                    self.next();
                    return self.parse_array_expr(open);
                }
                "fn" => {
                    self.next();
                    return self.parse_fn(open);
                }
                "if" => {
                    self.next();
                    return self.parse_if(open);
                }
                "do" => {
                    self.next();
                    return self.parse_do(open);
                }
                "as" => {
                    self.next();
                    return self.parse_as(open);
                }
                "and" => {
                    self.next();
                    return self.parse_and(open);
                }
                "or" => {
                    self.next();
                    return self.parse_or(open);
                }
                "tuple" => {
                    self.next();
                    return self.parse_tuple_expr(open);
                }
                "get" => {
                    self.next();
                    return self.parse_get_expr(open);
                }
                "match" => {
                    self.next();
                    return self.parse_match_expr(open);
                }
                "==>" => {
                    self.next();
                    return self.parse_binary_logic(open, "==>", false);
                }
                "<=>" => {
                    self.next();
                    return self.parse_binary_logic(open, "<=>", true);
                }
                "forall" => {
                    self.next();
                    return self.parse_quantifier(open, "forall", true);
                }
                "exists" => {
                    self.next();
                    return self.parse_quantifier(open, "exists", false);
                }
                "let-ghost" => {
                    self.next();
                    return self.parse_let_ghost(open);
                }
                "ghost" => {
                    self.next();
                    return self.parse_ghost_expr(open);
                }
                "defn" | "defspec" | "defrecord" | "deftype" => {
                    let sp = self.next().unwrap().span;
                    return Err(CompileError::new(
                        "parse",
                        format!("`{head}` is only allowed at top level"),
                        sp,
                    ));
                }
                "requires" | "ensures" => {
                    let sp = self.next().unwrap().span;
                    return Err(CompileError::new(
                        "parse",
                        format!(
                            "`{head}` is only allowed as a leading contract clause in `defn` or `letrec`"
                        ),
                        sp,
                    ));
                }
                _ => {}
            }
        }

        if matches!(self.peek_kind(), Some(Token::RParen)) {
            let close = self.next().unwrap().span;
            return Err(CompileError::new(
                "parse",
                "empty call expression `()`; use `nil` for unit",
                open.merge(close),
            ));
        }

        let callee = self.parse_expr()?;
        let mut args = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            args.push(self.parse_expr()?);
        }
        let close = self.expect_token(Token::RParen, "`)` to close call expression")?;
        Ok(Spanned::new(
            Expr::Call {
                callee: Box::new(callee),
                args,
            },
            open.merge(close),
        ))
    }

    fn parse_tuple_expr(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let mut elems = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            elems.push(self.parse_expr()?);
        }
        let close = self.expect_token(Token::RParen, "`)` to close `tuple`")?;
        let span = open.merge(close);
        if elems.len() < 2 {
            return Err(CompileError::new(
                "parse",
                "`tuple` requires at least 2 elements",
                span,
            ));
        }
        Ok(Spanned::new(Expr::Tuple(elems), span))
    }

    fn parse_get_expr(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let target = self.parse_expr()?;
        let field = match self.next() {
            Some(Spanned {
                node: Token::Int(v, None),
                span,
            }) => {
                if v < 0 {
                    return Err(CompileError::new(
                        "parse",
                        format!("tuple index `{v}` must be non-negative"),
                        span,
                    ));
                }
                let idx = usize::try_from(v).map_err(|_| {
                    CompileError::new("parse", format!("tuple index `{v}` is too large"), span)
                })?;
                FieldAccess::Index(idx, span)
            }
            Some(Spanned {
                node: Token::Ident(name),
                span,
            }) => FieldAccess::Name(name, span),
            Some(other) => {
                return Err(CompileError::new(
                    "parse",
                    format!(
                        "expected field name or non-negative integer index in `get`, found {:?}",
                        other.node
                    ),
                    other.span,
                ));
            }
            None => {
                return Err(CompileError::new(
                    "parse",
                    "expected field name or tuple index in `get`, found end of input",
                    self.eof_span(),
                ));
            }
        };
        let close = self.expect_token(Token::RParen, "`)` to close `get`")?;
        Ok(Spanned::new(
            Expr::FieldGet {
                target: Box::new(target),
                field,
            },
            open.merge(close),
        ))
    }

    fn parse_match_expr(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let scrutinee = self.parse_expr()?;
        let mut arms = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            let arm_open = self.expect_token(Token::LBracket, "`[` to start `match` arm")?;
            let pattern = self.parse_pattern()?;
            let mut body = Vec::new();
            while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
                body.push(self.parse_expr()?);
            }
            if body.is_empty() {
                return Err(CompileError::new(
                    "parse",
                    "`match` arm requires at least one body expression",
                    arm_open,
                ));
            }
            let arm_close = self.expect_token(Token::RBracket, "`]` to close `match` arm")?;
            arms.push(MatchArm {
                pattern,
                body,
                span: arm_open.merge(arm_close),
            });
        }
        let close = self.expect_token(Token::RParen, "`)` to close `match`")?;
        let span = open.merge(close);
        if arms.is_empty() {
            return Err(CompileError::new(
                "parse",
                "`match` requires at least one arm",
                span,
            ));
        }
        Ok(Spanned::new(
            Expr::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span,
        ))
    }

    fn parse_pattern(&mut self) -> Result<Spanned<Pattern>, CompileError> {
        let tok = self.next().ok_or_else(|| {
            CompileError::new(
                "parse",
                "expected pattern, found end of input",
                self.eof_span(),
            )
        })?;
        match tok.node {
            Token::Int(v, w) => Ok(Spanned::new(Pattern::IntLit(v, w), tok.span)),
            Token::Float(v, w) => Ok(Spanned::new(Pattern::FloatLit(v, w), tok.span)),
            Token::Char(c) => Ok(Spanned::new(Pattern::CharLit(c), tok.span)),
            Token::Str(s) => Ok(Spanned::new(Pattern::StrLit(s), tok.span)),
            Token::Ident(s) => match s.as_str() {
                "_" => Ok(Spanned::new(Pattern::Wildcard, tok.span)),
                "true" => Ok(Spanned::new(Pattern::BoolLit(true), tok.span)),
                "false" => Ok(Spanned::new(Pattern::BoolLit(false), tok.span)),
                "nil" => Ok(Spanned::new(Pattern::NilLit, tok.span)),
                _ => Ok(Spanned::new(Pattern::Var(s), tok.span)),
            },
            Token::LParen => {
                let open = tok.span;
                let (head, _) = self.expect_ident("constructor or `tuple` in pattern")?;
                let mut args = Vec::new();
                while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
                    args.push(self.parse_pattern()?);
                }
                let close = self.expect_token(Token::RParen, "`)` to close pattern")?;
                let span = open.merge(close);
                if head == "tuple" {
                    if args.len() < 2 {
                        return Err(CompileError::new(
                            "parse",
                            "tuple pattern requires at least 2 sub-patterns",
                            span,
                        ));
                    }
                    Ok(Spanned::new(Pattern::Tuple(args), span))
                } else {
                    Ok(Spanned::new(Pattern::Ctor { name: head, args }, span))
                }
            }
            other => Err(CompileError::new(
                "parse",
                format!("unexpected token `{other:?}` in pattern"),
                tok.span,
            )),
        }
    }

    fn parse_let(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        self.expect_token(Token::LBracket, "`[` for `let` bindings")?;
        let mut bindings = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
            let (ty, ty_start) = if matches!(self.peek_kind(), Some(Token::Caret)) {
                let caret = self.next().unwrap().span;
                let t = self.parse_type_expr()?;
                (Some(t), Some(caret))
            } else {
                (None, None)
            };
            let (name, name_span) = self.expect_ident("binding name in `let`")?;
            let value = self.parse_expr()?;
            let span = ty_start.unwrap_or(name_span).merge(value.span);
            bindings.push(LetBinding {
                name,
                ty,
                value,
                span,
            });
        }
        self.expect_token(Token::RBracket, "`]` to close `let` bindings")?;

        let mut body = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            body.push(self.parse_expr()?);
        }
        if body.is_empty() {
            return Err(CompileError::new(
                "parse",
                "`let` requires at least one body expression",
                open,
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close `let`")?;
        Ok(Spanned::new(
            Expr::Let { bindings, body },
            open.merge(close),
        ))
    }

    fn parse_letrec(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        self.expect_token(Token::LBracket, "`[` for `letrec` bindings")?;
        let mut bindings = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
            let mut effect: Option<EffectAnnotation> = None;
            let mut ty: Option<TypeExpr> = None;
            let mut start_span: Option<Span> = None;
            while matches!(self.peek_kind(), Some(Token::Caret)) {
                let caret = self.next().unwrap().span;
                if start_span.is_none() {
                    start_span = Some(caret);
                }
                match self.peek_kind() {
                    Some(Token::Ident(s)) if s == "pure" || s == "total" => {
                        let (tag, tag_span) = self.expect_ident("effect annotation")?;
                        let ann = if tag == "pure" {
                            EffectAnnotation::Pure
                        } else {
                            EffectAnnotation::Total
                        };
                        if effect.is_some() {
                            return Err(CompileError::new(
                                "parse",
                                "duplicate effect annotation on `letrec` binding (`^total` already implies `^pure`)",
                                caret.merge(tag_span),
                            ));
                        }
                        effect = Some(ann);
                    }
                    _ => {
                        if ty.is_some() {
                            return Err(CompileError::new(
                                "parse",
                                "duplicate type annotation on `letrec` binding",
                                caret,
                            ));
                        }
                        ty = Some(self.parse_type_expr()?);
                    }
                }
            }
            let (name, name_span) = self.expect_ident("binding name in `letrec`")?;
            let fn_open = match self.peek_kind() {
                Some(Token::LParen) => {
                    let open_tok = self.next().unwrap().span;
                    match self.peek_kind() {
                        Some(Token::Ident(s)) if s == "fn" => {
                            self.next();
                            open_tok
                        }
                        _ => {
                            return Err(CompileError::new(
                                "parse",
                                format!(
                                    "`letrec` binding `{name}` initializer must be a `(fn [...] ...)` expression"
                                ),
                                open_tok,
                            ));
                        }
                    }
                }
                _ => {
                    let sp = self.peek().map_or(self.eof_span(), |t| t.span);
                    return Err(CompileError::new(
                        "parse",
                        format!(
                            "`letrec` binding `{name}` initializer must be a `(fn [...] ...)` expression"
                        ),
                        sp,
                    ));
                }
            };
            let params = self.parse_params()?;
            let ret_ty = self.parse_optional_ret_ty()?;
            let contract = self.parse_contract_clauses()?;
            let mut fn_body = Vec::new();
            while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
                fn_body.push(self.parse_expr()?);
            }
            if fn_body.is_empty() {
                return Err(CompileError::new(
                    "parse",
                    format!("`letrec` binding `{name}` requires at least one body expression"),
                    fn_open,
                ));
            }
            let fn_close = self.expect_token(Token::RParen, "`)` to close `fn` in `letrec`")?;
            let fn_span = fn_open.merge(fn_close);
            let span = start_span.unwrap_or(name_span).merge(fn_span);
            bindings.push(LetRecBinding {
                name,
                effect,
                ty,
                params,
                ret_ty,
                contract,
                body: fn_body,
                fn_span,
                span,
            });
        }
        self.expect_token(Token::RBracket, "`]` to close `letrec` bindings")?;

        let mut body = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            body.push(self.parse_expr()?);
        }
        if body.is_empty() {
            return Err(CompileError::new(
                "parse",
                "`letrec` requires at least one body expression",
                open,
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close `letrec`")?;
        Ok(Spanned::new(
            Expr::LetRec { bindings, body },
            open.merge(close),
        ))
    }

    fn parse_array_expr(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let mut elems = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            elems.push(self.parse_expr()?);
        }
        let close = self.expect_token(Token::RParen, "`)` to close `array`")?;
        Ok(Spanned::new(Expr::Array(elems), open.merge(close)))
    }

    fn parse_fn(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let params = self.parse_params()?;
        let ret_ty = self.parse_optional_ret_ty()?;
        let mut body = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            body.push(self.parse_expr()?);
        }
        if body.is_empty() {
            return Err(CompileError::new(
                "parse",
                "`fn` requires at least one body expression",
                open,
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close `fn`")?;
        Ok(Spanned::new(
            Expr::Fn {
                params,
                ret_ty,
                body,
            },
            open.merge(close),
        ))
    }

    fn parse_binary_logic(
        &mut self,
        open: Span,
        name: &str,
        is_iff: bool,
    ) -> Result<Spanned<Expr>, CompileError> {
        let lhs = self.parse_expr()?;
        let rhs = self.parse_expr()?;
        if !matches!(self.peek_kind(), Some(Token::RParen)) {
            let sp = self.peek().map_or(self.eof_span(), |t| t.span);
            return Err(CompileError::new(
                "parse",
                format!("`{name}` expects exactly 2 boolean arguments"),
                open.merge(sp),
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close logic expression")?;
        let node = if is_iff {
            Expr::Iff {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }
        } else {
            Expr::Implies {
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            }
        };
        Ok(Spanned::new(node, open.merge(close)))
    }

    fn parse_quantifier(
        &mut self,
        open: Span,
        name: &str,
        is_forall: bool,
    ) -> Result<Spanned<Expr>, CompileError> {
        let binders = self.parse_params()?;
        if binders.is_empty() {
            return Err(CompileError::new(
                "parse",
                format!("`{name}` requires at least one bound variable"),
                open,
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for b in &binders {
            if !seen.insert(b.name.as_str()) {
                return Err(CompileError::new(
                    "parse",
                    format!("duplicate binder `{}` in `{name}`", b.name),
                    b.span,
                ));
            }
        }
        let body = self.parse_expr()?;
        if !matches!(self.peek_kind(), Some(Token::RParen)) {
            let sp = self.peek().map_or(self.eof_span(), |t| t.span);
            return Err(CompileError::new(
                "parse",
                format!("`{name}` expects a single body expression"),
                open.merge(sp),
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close quantifier")?;
        let node = if is_forall {
            Expr::Forall {
                binders,
                body: Box::new(body),
            }
        } else {
            Expr::Exists {
                binders,
                body: Box::new(body),
            }
        };
        Ok(Spanned::new(node, open.merge(close)))
    }

    fn parse_ghost_expr(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let inner = self.parse_expr()?;
        if !matches!(self.peek_kind(), Some(Token::RParen)) {
            let sp = self.peek().map_or(self.eof_span(), |t| t.span);
            return Err(CompileError::new(
                "parse",
                "`ghost` expects exactly 1 expression",
                open.merge(sp),
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close `ghost`")?;
        Ok(Spanned::new(
            Expr::Ghost(Box::new(inner)),
            open.merge(close),
        ))
    }

    fn parse_let_ghost(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        self.expect_token(Token::LBracket, "`[` for `let-ghost` bindings")?;
        let mut bindings = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
            let (ty, ty_start) = if matches!(self.peek_kind(), Some(Token::Caret)) {
                let caret = self.next().unwrap().span;
                let t = self.parse_type_expr()?;
                (Some(t), Some(caret))
            } else {
                (None, None)
            };
            let (name, name_span) = self.expect_ident("binding name in `let-ghost`")?;
            let value = self.parse_expr()?;
            let span = ty_start.unwrap_or(name_span).merge(value.span);
            bindings.push(LetBinding {
                name,
                ty,
                value,
                span,
            });
        }
        self.expect_token(Token::RBracket, "`]` to close `let-ghost` bindings")?;

        let mut body = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            body.push(self.parse_expr()?);
        }
        if body.is_empty() {
            return Err(CompileError::new(
                "parse",
                "`let-ghost` requires at least one body expression",
                open,
            ));
        }
        let close = self.expect_token(Token::RParen, "`)` to close `let-ghost`")?;
        Ok(Spanned::new(
            Expr::LetGhost { bindings, body },
            open.merge(close),
        ))
    }

    fn parse_if(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let cond = self.parse_expr()?;
        let then_br = self.parse_expr()?;
        let else_br = self.parse_expr()?;
        let close = self.expect_token(Token::RParen, "`)` to close `if` (requires else branch)")?;
        Ok(Spanned::new(
            Expr::If {
                cond: Box::new(cond),
                then_br: Box::new(then_br),
                else_br: Box::new(else_br),
            },
            open.merge(close),
        ))
    }

    fn parse_do(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let mut exprs = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            exprs.push(self.parse_expr()?);
        }
        let close = self.expect_token(Token::RParen, "`)` to close `do`")?;
        let span = open.merge(close);
        if exprs.is_empty() {
            Ok(Spanned::new(Expr::NilLit, span))
        } else {
            Ok(Spanned::new(Expr::Do(exprs), span))
        }
    }

    fn parse_as(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let ty = self.parse_type_expr()?;
        let expr = self.parse_expr()?;
        let close = self.expect_token(Token::RParen, "`)` to close `as`")?;
        Ok(Spanned::new(
            Expr::As {
                ty,
                expr: Box::new(expr),
            },
            open.merge(close),
        ))
    }

    fn parse_and(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let mut args = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            args.push(self.parse_expr()?);
        }
        let close = self.expect_token(Token::RParen, "`)` to close `and`")?;
        let span = open.merge(close);
        Ok(desugar_and(args, span))
    }

    fn parse_or(&mut self, open: Span) -> Result<Spanned<Expr>, CompileError> {
        let mut args = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
            args.push(self.parse_expr()?);
        }
        let close = self.expect_token(Token::RParen, "`)` to close `or`")?;
        let span = open.merge(close);
        Ok(desugar_or(args, span))
    }
}

fn desugar_and(args: Vec<Spanned<Expr>>, span: Span) -> Spanned<Expr> {
    let mut iter = args.into_iter().rev();
    let Some(last) = iter.next() else {
        return Spanned::new(Expr::BoolLit(true), span);
    };
    let mut acc = Spanned::new(
        Expr::As {
            ty: TypeExpr::Prim(PrimType::Bool),
            expr: Box::new(last),
        },
        span,
    );
    for cond in iter {
        let cspan = cond.span;
        acc = Spanned::new(
            Expr::If {
                cond: Box::new(cond),
                then_br: Box::new(acc),
                else_br: Box::new(Spanned::new(Expr::BoolLit(false), cspan)),
            },
            span,
        );
    }
    acc
}

fn desugar_or(args: Vec<Spanned<Expr>>, span: Span) -> Spanned<Expr> {
    let mut iter = args.into_iter().rev();
    let Some(last) = iter.next() else {
        return Spanned::new(Expr::BoolLit(false), span);
    };
    let mut acc = Spanned::new(
        Expr::As {
            ty: TypeExpr::Prim(PrimType::Bool),
            expr: Box::new(last),
        },
        span,
    );
    for cond in iter {
        let cspan = cond.span;
        acc = Spanned::new(
            Expr::If {
                cond: Box::new(cond),
                then_br: Box::new(Spanned::new(Expr::BoolLit(true), cspan)),
                else_br: Box::new(acc),
            },
            span,
        );
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defrecord_one_vs_two_bracket_disambiguation() {
        let prog = parse(
            r#"
            (defrecord Empty [])
            (defrecord Point [^i64 x ^i64 y])
            (defrecord Phantom [a] [])
            (defrecord Pair [a b] [^a first ^b second])
            "#,
        )
        .expect("parse defrecords");

        assert_eq!(prog.records.len(), 4);
        assert!(prog.records[0].type_params.is_empty());
        assert!(prog.records[0].fields.is_empty());

        assert!(prog.records[1].type_params.is_empty());
        assert_eq!(prog.records[1].fields.len(), 2);

        assert_eq!(prog.records[2].type_params.len(), 1);
        assert!(prog.records[2].fields.is_empty());

        assert_eq!(prog.records[3].type_params.len(), 2);
        assert_eq!(prog.records[3].fields.len(), 2);
    }

    #[test]
    fn desugars_empty_and_variadic_and_or_and_empty_do() {
        let prog = parse(
            r#"
            (defn main []
              (and)
              (or)
              (do))
            "#,
        )
        .expect("parse");
        let body = &prog.defns[0].body;
        assert_eq!(body[0].node, Expr::BoolLit(true));
        assert_eq!(body[1].node, Expr::BoolLit(false));
        assert_eq!(body[2].node, Expr::NilLit);
    }

    #[test]
    fn rejects_malformed_syntax() {
        let cases = [
            ("(defn f [x] x", "expected `)`"),
            ("(defn f [x", "expected `]`"),
            ("(defn f [x])", "requires at least one body"),
            ("(defn main [] ())", "empty call expression"),
            ("(defn main [] (tuple 1))", "at least 2 elements"),
            ("(defn main [] (if true 1))", "expected"),
            ("(defn main [] (let [x 1]))", "at least one body"),
            ("(defn main [] (fn [x]))", "at least one body"),
            ("(defn main [] (match 1))", "at least one arm"),
            ("(defn main [] (match 1 [_]))", "at least one body"),
            ("(defn main [] (get x -1))", "must be non-negative"),
            (
                "(defn main [] (defn inner [] nil))",
                "only allowed at top level",
            ),
            (
                "(defn main [] (deftype T (A)))",
                "only allowed at top level",
            ),
            ("(deftype Empty)", "requires at least one variant"),
            ("(defn f [^(tuple i64) x] x)", "at least 2 element types"),
            ("(defn f [^(Option) x] x)", "has no arguments"),
            (
                "(defn main [] (match t [(tuple x) x]))",
                "at least 2 sub-patterns",
            ),
            (
                "(defn main [] (letrec [x 42] x))",
                "must be a `(fn [...] ...)` expression",
            ),
            (
                "(defn main [] (letrec [f (fn [x] x)]))",
                "at least one body",
            ),
            ("(defn f [^(array) x] x)", "expects exactly 1 element type"),
            (
                "(defn f [^(array i64 bool) x] x)",
                "expects exactly 1 element type",
            ),
        ];

        for (src, expected_substr) in cases {
            let err = parse(src).unwrap_err();
            assert_eq!(err.stage, "parse", "src: {src}");
            assert!(
                err.message.contains(expected_substr),
                "src: {src}\nexpected `{expected_substr}` in `{}`",
                err.message
            );
        }
    }
}
