use crate::ast::{FloatWidth, IntWidth};
use crate::span::{CompileError, Span, Spanned};

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    LParen,
    RParen,
    LBracket,
    RBracket,
    Caret,
    Int(i128, Option<IntWidth>),
    Float(f64, Option<FloatWidth>),
    Char(char),
    Ident(String),
}

pub fn tokenize(source: &str) -> Result<Vec<Spanned<Token>>, CompileError> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        // Whitespace (Clojure treats commas as whitespace too)
        if b.is_ascii_whitespace() || b == b',' {
            i += 1;
            continue;
        }
        // Line comment
        if b == b';' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        match b {
            b'(' => {
                tokens.push(Spanned::new(Token::LParen, Span::new(i, i + 1)));
                i += 1;
            }
            b')' => {
                tokens.push(Spanned::new(Token::RParen, Span::new(i, i + 1)));
                i += 1;
            }
            b'[' => {
                tokens.push(Spanned::new(Token::LBracket, Span::new(i, i + 1)));
                i += 1;
            }
            b']' => {
                tokens.push(Spanned::new(Token::RBracket, Span::new(i, i + 1)));
                i += 1;
            }
            b'^' => {
                tokens.push(Spanned::new(Token::Caret, Span::new(i, i + 1)));
                i += 1;
            }
            b'\\' => {
                let start = i;
                i += 1;
                if i >= len {
                    return Err(CompileError::new(
                        "lex",
                        "unterminated character literal",
                        Span::new(start, i),
                    ));
                }
                let ch_start = i;
                let first_char = source[ch_start..].chars().next().unwrap();
                let first_end = ch_start + first_char.len_utf8();
                // Check if this is a multi-character named char literal like \newline, \space
                if first_char.is_ascii_alphabetic()
                    && first_end < len
                    && bytes[first_end].is_ascii_alphabetic()
                {
                    let mut end = first_end;
                    while end < len && !is_delimiter(bytes[end]) {
                        end += 1;
                    }
                    let name = &source[ch_start..end];
                    let ch = match name {
                        "newline" => '\n',
                        "space" => ' ',
                        "tab" => '\t',
                        "return" => '\r',
                        "nul" => '\0',
                        _ => {
                            return Err(CompileError::new(
                                "lex",
                                format!("unknown character literal `\\{name}`"),
                                Span::new(start, end),
                            ));
                        }
                    };
                    tokens.push(Spanned::new(Token::Char(ch), Span::new(start, end)));
                    i = end;
                } else {
                    tokens.push(Spanned::new(
                        Token::Char(first_char),
                        Span::new(start, first_end),
                    ));
                    i = first_end;
                }
            }
            _ => {
                let start = i;
                while i < len && !is_delimiter(bytes[i]) {
                    i += 1;
                }
                let slice = &source[start..i];
                let span = Span::new(start, i);
                let tok = classify_atom(slice, span)?;
                tokens.push(Spanned::new(tok, span));
            }
        }
    }

    Ok(tokens)
}

fn is_delimiter(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(b, b'(' | b')' | b'[' | b']' | b';' | b',' | b'^')
}

fn classify_atom(slice: &str, span: Span) -> Result<Token, CompileError> {
    let bytes = slice.as_bytes();
    let starts_number = bytes[0].is_ascii_digit()
        || (bytes[0] == b'-' && bytes.len() > 1 && bytes[1].is_ascii_digit());

    if !starts_number {
        return Ok(Token::Ident(slice.to_string()));
    }

    // Float with suffix or decimal point
    if let Some(num) = slice.strip_suffix("f32") {
        let val = parse_float(num, span)?;
        return Ok(Token::Float(val, Some(FloatWidth::F32)));
    }
    if let Some(num) = slice.strip_suffix("f64") {
        let val = parse_float(num, span)?;
        return Ok(Token::Float(val, Some(FloatWidth::F64)));
    }
    if let Some(num) = slice.strip_suffix("i32") {
        let val = parse_int(num, span)?;
        return Ok(Token::Int(val, Some(IntWidth::I32)));
    }
    if let Some(num) = slice.strip_suffix("i64") {
        let val = parse_int(num, span)?;
        return Ok(Token::Int(val, Some(IntWidth::I64)));
    }

    if slice.contains('.') {
        let val = parse_float(slice, span)?;
        Ok(Token::Float(val, None))
    } else {
        let val = parse_int(slice, span)?;
        Ok(Token::Int(val, None))
    }
}

fn parse_int(s: &str, span: Span) -> Result<i128, CompileError> {
    s.parse::<i128>()
        .map_err(|_| CompileError::new("lex", format!("invalid integer literal `{s}`"), span))
}

fn parse_float(s: &str, span: Span) -> Result<f64, CompileError> {
    s.parse::<f64>()
        .map_err(|_| CompileError::new("lex", format!("invalid float literal `{s}`"), span))
}
