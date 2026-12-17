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
    Str(String),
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
            b'"' => {
                let start = i;
                i += 1;
                let mut buf = String::new();
                let mut closed = false;
                while i < len {
                    match bytes[i] {
                        b'"' => {
                            i += 1;
                            closed = true;
                            break;
                        }
                        b'\\' => {
                            let esc_start = i;
                            i += 1;
                            if i >= len {
                                return Err(CompileError::new(
                                    "lex",
                                    "unterminated string literal",
                                    Span::new(start, i),
                                ));
                            }
                            match bytes[i] {
                                b'"' => {
                                    buf.push('"');
                                    i += 1;
                                }
                                b'\\' => {
                                    buf.push('\\');
                                    i += 1;
                                }
                                b'n' => {
                                    buf.push('\n');
                                    i += 1;
                                }
                                b'r' => {
                                    buf.push('\r');
                                    i += 1;
                                }
                                b't' => {
                                    buf.push('\t');
                                    i += 1;
                                }
                                b'0' => {
                                    buf.push('\0');
                                    i += 1;
                                }
                                b'u' => {
                                    i += 1;
                                    if i >= len || bytes[i] != b'{' {
                                        return Err(CompileError::new(
                                            "lex",
                                            "expected `{` after `\\u` in string escape",
                                            Span::new(esc_start, i.min(len)),
                                        ));
                                    }
                                    i += 1;
                                    let hex_start = i;
                                    while i < len && bytes[i] != b'}' {
                                        if !bytes[i].is_ascii_hexdigit() {
                                            return Err(CompileError::new(
                                                "lex",
                                                "invalid hex digit in `\\u{...}` string escape",
                                                Span::new(esc_start, i + 1),
                                            ));
                                        }
                                        i += 1;
                                    }
                                    if i >= len {
                                        return Err(CompileError::new(
                                            "lex",
                                            "unterminated `\\u{...}` escape in string literal",
                                            Span::new(esc_start, i),
                                        ));
                                    }
                                    let hex = &source[hex_start..i];
                                    i += 1; // consume '}'
                                    if hex.is_empty() || hex.len() > 6 {
                                        return Err(CompileError::new(
                                            "lex",
                                            format!(
                                                "`\\u{{{hex}}}` escape requires 1 to 6 hex digits"
                                            ),
                                            Span::new(esc_start, i),
                                        ));
                                    }
                                    let code = u32::from_str_radix(hex, 16).map_err(|_| {
                                        CompileError::new(
                                            "lex",
                                            format!("invalid Unicode escape `\\u{{{hex}}}`"),
                                            Span::new(esc_start, i),
                                        )
                                    })?;
                                    let ch = char::from_u32(code).ok_or_else(|| {
                                        CompileError::new(
                                            "lex",
                                            format!("invalid Unicode scalar value `\\u{{{hex}}}`"),
                                            Span::new(esc_start, i),
                                        )
                                    })?;
                                    buf.push(ch);
                                }
                                _ => {
                                    let bad = source[i..].chars().next().unwrap();
                                    let end = i + bad.len_utf8();
                                    return Err(CompileError::new(
                                        "lex",
                                        format!("unknown string escape `\\{bad}`"),
                                        Span::new(esc_start, end),
                                    ));
                                }
                            }
                        }
                        _ => {
                            let ch = source[i..].chars().next().unwrap();
                            buf.push(ch);
                            i += ch.len_utf8();
                        }
                    }
                }
                if !closed {
                    return Err(CompileError::new(
                        "lex",
                        "unterminated string literal",
                        Span::new(start, i),
                    ));
                }
                tokens.push(Spanned::new(Token::Str(buf), Span::new(start, i)));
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
    b.is_ascii_whitespace() || matches!(b, b'(' | b')' | b'[' | b']' | b';' | b',' | b'^' | b'"')
}

fn classify_atom(slice: &str, span: Span) -> Result<Token, CompileError> {
    let bytes = slice.as_bytes();
    let starts_number = bytes[0].is_ascii_digit()
        || (bytes[0] == b'-' && bytes.len() > 1 && bytes[1].is_ascii_digit());

    if !starts_number {
        return Ok(Token::Ident(slice.to_string()));
    }

    // Float with suffix, decimal point, or exponent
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

    if slice.contains('.') || slice.contains('e') || slice.contains('E') {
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
    let val = s
        .parse::<f64>()
        .map_err(|_| CompileError::new("lex", format!("invalid float literal `{s}`"), span))?;
    if !val.is_finite() {
        return Err(CompileError::new(
            "lex",
            format!("float literal `{s}` out of range"),
            span,
        ));
    }
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Token> {
        tokenize(src)
            .expect("tokenize should succeed")
            .into_iter()
            .map(|t| t.node)
            .collect()
    }

    #[test]
    fn numeric_boundaries_and_suffixes() {
        assert_eq!(
            kinds("-9223372036854775808 9223372036854775807 -2147483648i32 2147483647i32 0i64"),
            vec![
                Token::Int(i64::MIN as i128, None),
                Token::Int(i64::MAX as i128, None),
                Token::Int(i32::MIN as i128, Some(IntWidth::I32)),
                Token::Int(i32::MAX as i128, Some(IntWidth::I32)),
                Token::Int(0, Some(IntWidth::I64)),
            ]
        );
        assert_eq!(
            kinds("-0.5 1.25f32 2.0f64 1f32 0f64"),
            vec![
                Token::Float(-0.5, None),
                Token::Float(1.25, Some(FloatWidth::F32)),
                Token::Float(2.0, Some(FloatWidth::F64)),
                Token::Float(1.0, Some(FloatWidth::F32)),
                Token::Float(0.0, Some(FloatWidth::F64)),
            ]
        );
        assert_eq!(
            kinds(
                "1e-7 1e7 1e+7 -2.5E-4 1E20 1e-7f32 1e20f64 1.7976931348623157e308 -1.7976931348623157e308"
            ),
            vec![
                Token::Float(1e-7, None),
                Token::Float(1e7, None),
                Token::Float(1e7, None),
                Token::Float(-2.5e-4, None),
                Token::Float(1e20, None),
                Token::Float(1e-7, Some(FloatWidth::F32)),
                Token::Float(1e20, Some(FloatWidth::F64)),
                Token::Float(f64::MAX, None),
                Token::Float(f64::MIN, None),
            ]
        );
    }

    #[test]
    fn minus_disambiguation() {
        assert_eq!(
            kinds("- -foo -> -42 -1.5"),
            vec![
                Token::Ident("-".into()),
                Token::Ident("-foo".into()),
                Token::Ident("->".into()),
                Token::Int(-42, None),
                Token::Float(-1.5, None),
            ]
        );
    }

    #[test]
    fn char_literals_and_named_escapes() {
        assert_eq!(
            kinds(r"\a \0 \\ \( \) \newline \space \tab \return \nul \λ"),
            vec![
                Token::Char('a'),
                Token::Char('0'),
                Token::Char('\\'),
                Token::Char('('),
                Token::Char(')'),
                Token::Char('\n'),
                Token::Char(' '),
                Token::Char('\t'),
                Token::Char('\r'),
                Token::Char('\0'),
                Token::Char('λ'),
            ]
        );
    }

    #[test]
    fn comments_and_commas_as_whitespace() {
        assert_eq!(
            kinds("(a, b, ; comment\n c); eof comment without newline"),
            vec![
                Token::LParen,
                Token::Ident("a".into()),
                Token::Ident("b".into()),
                Token::Ident("c".into()),
                Token::RParen,
            ]
        );
    }

    #[test]
    fn lexer_rejects_malformed_chars_and_numbers() {
        let err = tokenize(r"\").unwrap_err();
        assert_eq!(err.stage, "lex");
        assert!(err.message.contains("unterminated character"));

        let err = tokenize(r"\bogus").unwrap_err();
        assert_eq!(err.stage, "lex");
        assert!(err.message.contains("unknown character literal"));

        let err = tokenize("12abc").unwrap_err();
        assert_eq!(err.stage, "lex");
        assert!(err.message.contains("invalid integer"));

        let err = tokenize("1.2.3").unwrap_err();
        assert_eq!(err.stage, "lex");
        assert!(err.message.contains("invalid float"));

        for bad_float in ["1e", "1e-", "1e+", "1eabc", "1e1.5", "1e2e3"] {
            let err = tokenize(bad_float).unwrap_err();
            assert_eq!(err.stage, "lex", "src: {bad_float}");
            assert!(
                err.message.contains("invalid float"),
                "src: {bad_float}, got: {}",
                err.message
            );
        }

        let err = tokenize("1e1i64").unwrap_err();
        assert_eq!(err.stage, "lex");
        assert!(err.message.contains("invalid integer"));

        for overflow in ["1e309", "-1e309", "1.0e309", "1e309f32", "1e309f64"] {
            let err = tokenize(overflow).unwrap_err();
            assert_eq!(err.stage, "lex", "src: {overflow}");
            assert!(
                err.message.contains("out of range"),
                "src: {overflow}, got: {}",
                err.message
            );
        }
    }

    #[test]
    fn string_literals_and_escapes() {
        assert_eq!(
            kinds(r#""" "hello\n\t\r\0\"\\" "안녕 \u{1F600} \u{41}""#),
            vec![
                Token::Str("".into()),
                Token::Str("hello\n\t\r\0\"\\".into()),
                Token::Str("안녕 😀 A".into()),
            ]
        );
    }

    #[test]
    fn lexer_rejects_malformed_strings() {
        for (src, substr) in [
            (r#""unterminated"#, "unterminated string"),
            (r#""bad\x""#, "unknown string escape"),
            (r#""bad\u1234""#, "expected `{`"),
            (r#""bad\u{}""#, "1 to 6 hex digits"),
            (r#""bad\u{D800}""#, "invalid Unicode scalar"),
            (r#""bad\u{110000}""#, "invalid Unicode scalar"),
            (r#""bad\u{123g}""#, "invalid hex digit"),
            (r#""bad\u{12"#, "unterminated `\\u{...}`"),
        ] {
            let err = tokenize(src).unwrap_err();
            assert_eq!(err.stage, "lex", "src: {src}");
            assert!(
                err.message.contains(substr),
                "src: {src}\nexpected `{substr}` in `{}`",
                err.message
            );
        }
    }
}
