use crate::ast::{Defn, Expr, LetBinding, Param, PrimType, Program, TypeExpr};
use crate::lexer::{Token, tokenize};
use crate::span::{CompileError, Span, Spanned};

pub fn parse(source: &str) -> Result<Program, CompileError> {
    let tokens = tokenize(source)?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        source_len: source.len(),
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
        let mut defns = Vec::new();
        while self.peek().is_some() {
            defns.push(self.parse_defn()?);
        }
        Ok(Program { defns })
    }

    fn parse_defn(&mut self) -> Result<Defn, CompileError> {
        let open = self.expect_token(Token::LParen, "`(` to start top-level `defn`")?;
        let (kw, kw_span) = self.expect_ident("`defn`")?;
        if kw != "defn" {
            return Err(CompileError::new(
                "parse",
                format!("expected top-level `defn`, found `{kw}`"),
                kw_span,
            ));
        }
        let (name, _) = self.expect_ident("function name")?;
        let params = self.parse_params()?;
        let ret_ty = self.parse_optional_ret_ty()?;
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
            params,
            ret_ty,
            body,
            span: open.merge(close),
        })
    }

    fn parse_params(&mut self) -> Result<Vec<Param>, CompileError> {
        self.expect_token(Token::LBracket, "`[` for parameter list")?;
        let mut params = Vec::new();
        while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
            let (ty, ty_start) = if matches!(self.peek_kind(), Some(Token::Caret)) {
                let caret = self.next().unwrap().span;
                let t = self.parse_type_expr()?;
                (Some(t), Some(caret))
            } else {
                (None, None)
            };
            let (name, name_span) = self.expect_ident("parameter name")?;
            let span = ty_start.map_or(name_span, |s| s.merge(name_span));
            params.push(Param { name, ty, span });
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
                    "i32" => PrimType::I32,
                    "i64" => PrimType::I64,
                    "f32" => PrimType::F32,
                    "f64" => PrimType::F64,
                    "bool" => PrimType::Bool,
                    "char" => PrimType::Char,
                    "unit" => PrimType::Unit,
                    _ => {
                        return Err(CompileError::new(
                            "parse",
                            format!("unknown type `{name}`"),
                            span,
                        ));
                    }
                };
                Ok(TypeExpr::Prim(prim))
            }
            Some(Spanned {
                node: Token::LParen,
                span: _,
            }) => {
                let (kw, kw_span) = self.expect_ident("`fn` in function type")?;
                if kw != "fn" {
                    return Err(CompileError::new(
                        "parse",
                        format!("expected `(fn [ParamTypes...] ReturnType)`, found `{kw}`"),
                        kw_span,
                    ));
                }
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
                "defn" => {
                    let sp = self.next().unwrap().span;
                    return Err(CompileError::new(
                        "parse",
                        "`defn` is only allowed at top level; use `fn` for local closures",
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
        Ok(Spanned::new(Expr::Let { bindings, body }, open.merge(close)))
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
