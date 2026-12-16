use std::fmt::Write;

use crate::ast::{FloatWidth, IntWidth};
use crate::lexer::{Token, tokenize};
use crate::span::{CompileError, Span, Spanned};

#[derive(Debug, Clone, PartialEq)]
pub enum SExprKind {
    Int(i128, Option<IntWidth>),
    Float(f64, Option<FloatWidth>),
    Char(char),
    Str(String),
    Ident(String),
    Caret(Box<SExpr>),
    List(Vec<SExpr>),
    Vector(Vec<SExpr>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SExpr {
    pub kind: SExprKind,
    pub span: Span,
    /// Hygiene mark (`0` = original user source; `> 0` = introduced by macro expansion `mark`).
    pub mark: u32,
}

impl SExpr {
    pub fn new(kind: SExprKind, span: Span) -> Self {
        Self {
            kind,
            span,
            mark: 0,
        }
    }

    pub fn with_mark(kind: SExprKind, span: Span, mark: u32) -> Self {
        Self { kind, span, mark }
    }

    pub fn as_ident(&self) -> Option<&str> {
        match &self.kind {
            SExprKind::Ident(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[SExpr]> {
        match &self.kind {
            SExprKind::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_vector(&self) -> Option<&[SExpr]> {
        match &self.kind {
            SExprKind::Vector(items) => Some(items),
            _ => None,
        }
    }
}

pub fn read(source: &str) -> Result<Vec<SExpr>, CompileError> {
    let tokens = tokenize(source)?;
    let mut reader = Reader {
        tokens,
        pos: 0,
        source_len: source.len(),
    };
    let mut forms = Vec::new();
    while reader.peek().is_some() {
        forms.push(reader.read_expr()?);
    }
    Ok(forms)
}

struct Reader {
    tokens: Vec<Spanned<Token>>,
    pos: usize,
    source_len: usize,
}

impl Reader {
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

    fn read_expr(&mut self) -> Result<SExpr, CompileError> {
        let tok = self.next().ok_or_else(|| {
            CompileError::new("parse", "unexpected end of input", self.eof_span())
        })?;
        match tok.node {
            Token::Int(v, w) => Ok(SExpr::new(SExprKind::Int(v, w), tok.span)),
            Token::Float(v, w) => Ok(SExpr::new(SExprKind::Float(v, w), tok.span)),
            Token::Char(c) => Ok(SExpr::new(SExprKind::Char(c), tok.span)),
            Token::Str(s) => Ok(SExpr::new(SExprKind::Str(s), tok.span)),
            Token::Ident(s) => Ok(SExpr::new(SExprKind::Ident(s), tok.span)),
            Token::Caret => {
                if matches!(
                    self.peek_kind(),
                    None | Some(Token::RParen) | Some(Token::RBracket)
                ) {
                    let span = self.peek().map_or(self.eof_span(), |t| t.span);
                    return Err(CompileError::new(
                        "parse",
                        "expected type expression after `^`",
                        span,
                    ));
                }
                let inner = self.read_expr()?;
                let span = tok.span.merge(inner.span);
                Ok(SExpr::new(SExprKind::Caret(Box::new(inner)), span))
            }
            Token::LParen => {
                let mut items = Vec::new();
                while !matches!(self.peek_kind(), Some(Token::RParen) | None) {
                    if matches!(self.peek_kind(), Some(Token::RBracket)) {
                        let bad = self.next().unwrap();
                        return Err(CompileError::new(
                            "parse",
                            "expected `)`, found `]`",
                            bad.span,
                        ));
                    }
                    items.push(self.read_expr()?);
                }
                let Some(close) = self.next() else {
                    return Err(CompileError::new(
                        "parse",
                        "expected `)` to close list, found end of input",
                        self.eof_span(),
                    ));
                };
                Ok(SExpr::new(
                    SExprKind::List(items),
                    tok.span.merge(close.span),
                ))
            }
            Token::LBracket => {
                let mut items = Vec::new();
                while !matches!(self.peek_kind(), Some(Token::RBracket) | None) {
                    if matches!(self.peek_kind(), Some(Token::RParen)) {
                        let bad = self.next().unwrap();
                        return Err(CompileError::new(
                            "parse",
                            "expected `]`, found `)`",
                            bad.span,
                        ));
                    }
                    items.push(self.read_expr()?);
                }
                let Some(close) = self.next() else {
                    return Err(CompileError::new(
                        "parse",
                        "expected `]` to close vector, found end of input",
                        self.eof_span(),
                    ));
                };
                Ok(SExpr::new(
                    SExprKind::Vector(items),
                    tok.span.merge(close.span),
                ))
            }
            Token::RParen => Err(CompileError::new("parse", "unexpected `)`", tok.span)),
            Token::RBracket => Err(CompileError::new("parse", "unexpected `]`", tok.span)),
        }
    }
}

/// Losslessly flattens a sequence of `SExpr` nodes back into a spanned token stream
/// for downstream AST parsing.
pub fn flatten_to_tokens(exprs: &[SExpr]) -> Vec<Spanned<Token>> {
    let mut out = Vec::new();
    for expr in exprs {
        flatten_one(expr, &mut out);
    }
    out
}

fn flatten_one(expr: &SExpr, out: &mut Vec<Spanned<Token>>) {
    match &expr.kind {
        SExprKind::Int(v, w) => out.push(Spanned::new(Token::Int(*v, *w), expr.span)),
        SExprKind::Float(v, w) => out.push(Spanned::new(Token::Float(*v, *w), expr.span)),
        SExprKind::Char(c) => out.push(Spanned::new(Token::Char(*c), expr.span)),
        SExprKind::Str(s) => out.push(Spanned::new(Token::Str(s.clone()), expr.span)),
        SExprKind::Ident(s) => out.push(Spanned::new(Token::Ident(s.clone()), expr.span)),
        SExprKind::Caret(inner) => {
            let caret_span = Span::new(expr.span.start, (expr.span.start + 1).min(expr.span.end));
            out.push(Spanned::new(Token::Caret, caret_span));
            flatten_one(inner, out);
        }
        SExprKind::List(items) => {
            let open_span = Span::new(expr.span.start, (expr.span.start + 1).min(expr.span.end));
            let close_span = Span::new(
                expr.span.end.saturating_sub(1).max(expr.span.start),
                expr.span.end,
            );
            out.push(Spanned::new(Token::LParen, open_span));
            for item in items {
                flatten_one(item, out);
            }
            out.push(Spanned::new(Token::RParen, close_span));
        }
        SExprKind::Vector(items) => {
            let open_span = Span::new(expr.span.start, (expr.span.start + 1).min(expr.span.end));
            let close_span = Span::new(
                expr.span.end.saturating_sub(1).max(expr.span.start),
                expr.span.end,
            );
            out.push(Spanned::new(Token::LBracket, open_span));
            for item in items {
                flatten_one(item, out);
            }
            out.push(Spanned::new(Token::RBracket, close_span));
        }
    }
}

pub fn format_program(forms: &[SExpr]) -> String {
    let mut out = String::new();
    for (idx, form) in forms.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        format_one(form, &mut out);
        out.push('\n');
    }
    out
}

pub fn format_sexpr(expr: &SExpr) -> String {
    let mut out = String::new();
    format_one(expr, &mut out);
    out
}

fn format_one(expr: &SExpr, out: &mut String) {
    match &expr.kind {
        SExprKind::Int(v, None) => write!(out, "{v}").unwrap(),
        SExprKind::Int(v, Some(IntWidth::I32)) => write!(out, "{v}i32").unwrap(),
        SExprKind::Int(v, Some(IntWidth::I64)) => write!(out, "{v}i64").unwrap(),
        SExprKind::Float(v, w) => {
            let mut s = format!("{v:?}");
            if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                s.push_str(".0");
            }
            out.push_str(&s);
            match w {
                Some(FloatWidth::F32) => out.push_str("f32"),
                Some(FloatWidth::F64) => out.push_str("f64"),
                None => {}
            }
        }
        SExprKind::Char(c) => match c {
            '\n' => out.push_str("\\newline"),
            ' ' => out.push_str("\\space"),
            '\t' => out.push_str("\\tab"),
            '\r' => out.push_str("\\return"),
            '\0' => out.push_str("\\nul"),
            other => {
                out.push('\\');
                out.push(*other);
            }
        },
        SExprKind::Str(s) => {
            out.push('"');
            for ch in s.chars() {
                match ch {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\0' => out.push_str("\\0"),
                    other => out.push(other),
                }
            }
            out.push('"');
        }
        SExprKind::Ident(s) => out.push_str(s),
        SExprKind::Caret(inner) => {
            out.push('^');
            format_one(inner, out);
        }
        SExprKind::List(items) => {
            out.push('(');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                format_one(item, out);
            }
            out.push(')');
        }
        SExprKind::Vector(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                format_one(item, out);
            }
            out.push(']');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_and_format_roundtrip() {
        let src = r#"(defn foo [^(Option i64) x ^str s] -> bool (and (= x (Some 42i32)) (= s "hi\n\"world\"")))"#;
        let forms = read(src).expect("read");
        assert_eq!(forms.len(), 1);
        let printed = format_sexpr(&forms[0]);
        let reparsed = read(&printed).expect("reread");
        // Strip spans for structural equality check
        assert_eq!(format_sexpr(&reparsed[0]), printed);
    }

    #[test]
    fn float_literal_format_and_read_roundtrip() {
        let cases = [
            "0.0000001",
            "1e-7",
            "-2.5E-4",
            "1e20",
            "100000000000000000000.0",
            "0.0000001f32",
            "1e20f64",
            "0.0",
            "-0.0",
            "1.0",
            "42.5",
        ];
        for src in cases {
            let forms = read(src).unwrap_or_else(|e| panic!("read `{src}` failed: {}", e.message));
            assert_eq!(forms.len(), 1);
            let SExprKind::Float(orig_val, orig_width) = forms[0].kind else {
                panic!("expected Float for `{src}`, got {:?}", forms[0].kind);
            };
            let printed = format_sexpr(&forms[0]);
            let reparsed = read(&printed).unwrap_or_else(|e| {
                panic!("reread `{printed}` (from `{src}`) failed: {}", e.message)
            });
            assert_eq!(reparsed.len(), 1);
            let SExprKind::Float(new_val, new_width) = reparsed[0].kind else {
                panic!(
                    "expected Float after roundtrip of `{src}` -> `{printed}`, got {:?}",
                    reparsed[0].kind
                );
            };
            assert_eq!(
                orig_val.to_bits(),
                new_val.to_bits(),
                "value mismatch for `{src}` -> `{printed}`"
            );
            assert_eq!(
                orig_width, new_width,
                "width mismatch for `{src}` -> `{printed}`"
            );
        }
    }

    #[test]
    fn rejects_unbalanced_delimiters_and_dangling_caret() {
        for (src, substr) in [
            ("(a b", "expected `)`"),
            ("[a b", "expected `]`"),
            ("(a ]", "expected `)`, found `]`"),
            ("[a )", "expected `]`, found `)`"),
            (")", "unexpected `)`"),
            ("]", "unexpected `]`"),
            ("^", "expected type expression after `^`"),
            ("(^)", "expected type expression after `^`"),
        ] {
            let err = read(src).unwrap_err();
            assert_eq!(err.stage, "parse", "src: {src}");
            assert!(
                err.message.contains(substr),
                "src: {src}\nexpected `{substr}` in `{}`",
                err.message
            );
        }
    }
}
