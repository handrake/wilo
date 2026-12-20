use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub fn merge(self, other: Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spanned<T> {
    pub node: T,
    pub span: Span,
}

impl<T> Spanned<T> {
    pub fn new(node: T, span: Span) -> Self {
        Self { node, span }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    pub stage: &'static str,
    pub message: String,
    pub span: Span,
    pub note: Option<Box<(String, Span)>>,
}

impl CompileError {
    pub fn new(stage: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            stage,
            message: message.into(),
            span,
            note: None,
        }
    }

    pub fn with_note(mut self, message: impl Into<String>, span: Span) -> Self {
        self.note = Some(Box::new((message.into(), span)));
        self
    }

    pub fn format_with_source(&self, filename: &str, source: &str) -> String {
        let mut out = format_diagnostic_block(
            filename,
            source,
            self.span,
            &format!("{} error", self.stage),
            &self.message,
        );
        if let Some(note) = &self.note {
            let (note_msg, note_span) = note.as_ref();
            out.push('\n');
            out.push_str(&format_diagnostic_block(
                filename, source, *note_span, "note", note_msg,
            ));
        }
        out
    }
}

fn format_diagnostic_block(
    filename: &str,
    source: &str,
    span: Span,
    level: &str,
    message: &str,
) -> String {
    let info = line_info(source, span.start);
    let end_byte = clamp_char_boundary(source, span.end.clamp(info.start_byte, info.line_end));
    let caret_len = if end_byte > info.start_byte {
        count_utf8_chars(&source[info.start_byte..end_byte]).max(1)
    } else {
        1
    };
    let carets = "^".repeat(caret_len);
    format!(
        "{}:{}:{}: {}: {}\n  |\n{:>3} | {}\n  | {}{}",
        filename,
        info.line,
        info.col,
        level,
        message,
        info.line,
        info.line_text,
        " ".repeat(info.col.saturating_sub(1)),
        carets
    )
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} error at {}..{}: {}",
            self.stage, self.span.start, self.span.end, self.message
        )
    }
}

impl std::error::Error for CompileError {}

struct LineInfo<'a> {
    line: usize,
    col: usize,
    start_byte: usize,
    line_end: usize,
    line_text: &'a str,
}

fn clamp_char_boundary(s: &str, mut byte_offset: usize) -> usize {
    if byte_offset > s.len() {
        byte_offset = s.len();
    }
    while byte_offset > 0 && !s.is_char_boundary(byte_offset) {
        byte_offset -= 1;
    }
    byte_offset
}

/// Count Unicode scalar values using a plain byte scan instead of `str::chars().count()`
/// (which uses SWAR/SIMD loops in `std`) to keep Kani/CBMC verification tractable.
fn count_utf8_chars(s: &str) -> usize {
    let mut count = 0;
    for &b in s.as_bytes() {
        // In valid UTF-8, continuation bytes match `10xxxxxx` (`(b & 0xC0) == 0x80`).
        if (b & 0xC0) != 0x80 {
            count += 1;
        }
    }
    count
}

fn line_info(source: &str, byte_offset: usize) -> LineInfo<'_> {
    let clamped = clamp_char_boundary(source, byte_offset);
    // Plain byte loops avoid `str::find`/`memchr` SWAR loops in `std` for CBMC tractability.
    let bytes = source.as_bytes();
    let mut line = 1;
    let mut line_start = 0;
    let mut i = 0;
    while i < clamped {
        if bytes[i] == b'\n' {
            line += 1;
            line_start = i + 1;
        }
        i += 1;
    }
    let mut line_end = line_start;
    while line_end < bytes.len() && bytes[line_end] != b'\n' {
        line_end += 1;
    }
    let col = count_utf8_chars(&source[line_start..clamped]) + 1;
    LineInfo {
        line,
        col,
        start_byte: clamped,
        line_end,
        line_text: &source[line_start..line_end],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_unicode_identifier_uses_char_count_not_byte_count() {
        let src = "(defn main [] (print-i64 미정의))";
        let start = src.find("미정의").unwrap();
        let end = start + "미정의".len();
        let err = CompileError::new("type", "unbound identifier `미정의`", Span::new(start, end));
        let formatted = err.format_with_source("test.wilo", src);
        let lines: Vec<&str> = formatted.lines().collect();

        assert_eq!(
            lines[0],
            "test.wilo:1:26: type error: unbound identifier `미정의`"
        );
        assert_eq!(lines[2], "  1 | (defn main [] (print-i64 미정의))");
        assert_eq!(lines[3], format!("  | {}^^^", " ".repeat(25)));
    }

    #[test]
    fn format_unicode_prefix_and_multiline_and_eof_spans() {
        let src = "(defn 쌍 [x]\n  미정의)";
        let start = src.find("미정의").unwrap();
        let end = start + "미정의".len();
        let err = CompileError::new("type", "unbound", Span::new(start, end));
        let formatted = err.format_with_source("a.wilo", src);
        let lines: Vec<&str> = formatted.lines().collect();
        assert_eq!(lines[0], "a.wilo:2:3: type error: unbound");
        assert_eq!(lines[3], "  |   ^^^");

        // Multi-line span clamps cleanly to the end of the starting line in chars
        let multi = CompileError::new("parse", "unclosed", Span::new(0, src.len()));
        let multi_fmt = multi.format_with_source("a.wilo", src);
        let m_lines: Vec<&str> = multi_fmt.lines().collect();
        assert_eq!(
            m_lines[3],
            format!("  | {}", "^".repeat("(defn 쌍 [x]".chars().count()))
        );

        // Zero-width EOF span renders a single caret
        let eof = CompileError::new("parse", "eof", Span::new(src.len(), src.len()));
        let eof_fmt = eof.format_with_source("a.wilo", src);
        let e_lines: Vec<&str> = eof_fmt.lines().collect();
        assert_eq!(e_lines[0], "a.wilo:2:7: parse error: eof");
        assert_eq!(e_lines[3], "  |       ^");
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    /// Build a symbolic valid UTF-8 string of up to 4 bytes covering representative
    /// 1-, 2-, 3-, and 4-byte scalar shapes as well as ASCII newlines.
    /// (Special-cased boundary lead bytes `E0`/`ED`/`EE`/`EF`/`F0`/`F4` are omitted
    /// for CBMC tractability; `clamp_char_boundary` depends only on continuation-byte
    /// structure, which is identical across all valid scalars of the same width.)
    fn any_utf8_bytes_up_to_4() -> ([u8; 4], usize) {
        let mut buf = [0u8; 4];
        let mut len = 0usize;

        match kani::any::<u8>() {
            // Empty string
            0 => {}
            // 1..=4 ASCII bytes (including '\n')
            1 => {
                let n: usize = kani::any();
                kani::assume((1..=4).contains(&n));
                for i in 0..n {
                    let b: u8 = kani::any();
                    kani::assume(b < 0x80);
                    buf[i] = b;
                }
                len = n;
            }
            // Optional ASCII + 2-byte UTF-8 scalar (e.g., U+0080..U+07FF) + optional ASCII
            2 => {
                let prefix = kani::any::<bool>();
                if prefix {
                    let b: u8 = kani::any();
                    kani::assume(b < 0x80);
                    buf[len] = b;
                    len += 1;
                }
                // Valid 2-byte UTF-8: [0xC2..=0xDF, 0x80..=0xBF]
                let b0: u8 = kani::any();
                let b1: u8 = kani::any();
                kani::assume((0xC2..=0xDF).contains(&b0));
                kani::assume((0x80..=0xBF).contains(&b1));
                buf[len] = b0;
                buf[len + 1] = b1;
                len += 2;
                if kani::any::<bool>() {
                    let b: u8 = kani::any();
                    kani::assume(b < 0x80);
                    buf[len] = b;
                    len += 1;
                }
            }
            // 3-byte UTF-8 scalar in U+1000..U+CFFF (e.g., Hangul '쌍' = EC 8C 8D) + optional ASCII
            3 => {
                // Valid 3-byte UTF-8: [0xE1..=0xEC, 0x80..=0xBF, 0x80..=0xBF]
                let b0: u8 = kani::any();
                let b1: u8 = kani::any();
                let b2: u8 = kani::any();
                kani::assume((0xE1..=0xEC).contains(&b0));
                kani::assume((0x80..=0xBF).contains(&b1));
                kani::assume((0x80..=0xBF).contains(&b2));
                buf[0] = b0;
                buf[1] = b1;
                buf[2] = b2;
                len = 3;
                if kani::any::<bool>() {
                    let b: u8 = kani::any();
                    kani::assume(b < 0x80);
                    buf[3] = b;
                    len = 4;
                }
            }
            // 4-byte UTF-8 scalar in U+40000..U+FFFFF (lead byte F1..F3)
            4 => {
                // Valid 4-byte UTF-8: [0xF1..=0xF3, 0x80..=0xBF, 0x80..=0xBF, 0x80..=0xBF]
                let b0: u8 = kani::any();
                let b1: u8 = kani::any();
                let b2: u8 = kani::any();
                let b3: u8 = kani::any();
                kani::assume((0xF1..=0xF3).contains(&b0));
                kani::assume((0x80..=0xBF).contains(&b1));
                kani::assume((0x80..=0xBF).contains(&b2));
                kani::assume((0x80..=0xBF).contains(&b3));
                buf = [b0, b1, b2, b3];
                len = 4;
            }
            _ => {
                kani::assume(false);
                unreachable!()
            }
        }

        (buf, len)
    }

    #[kani::proof]
    fn verify_span_merge_lattice() {
        let a = Span::new(kani::any(), kani::any());
        let b = Span::new(kani::any(), kani::any());
        let c = Span::new(kani::any(), kani::any());

        // Commutativity
        assert_eq!(a.merge(b), b.merge(a));
        // Idempotence
        assert_eq!(a.merge(a), a);
        // Associativity
        assert_eq!(a.merge(b).merge(c), a.merge(b.merge(c)));

        // Containment
        let m = a.merge(b);
        assert!(m.start <= a.start && m.start <= b.start);
        assert!(m.end >= a.end && m.end >= b.end);
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn verify_clamp_char_boundary() {
        let (buf, len) = any_utf8_bytes_up_to_4();
        let s = std::str::from_utf8(&buf[..len]).unwrap();
        let off: usize = kani::any();

        let clamped = clamp_char_boundary(s, off);
        let upper = off.min(s.len());

        assert!(clamped <= s.len());
        assert!(clamped <= off);
        assert!(s.is_char_boundary(clamped));

        // Maximality: no larger char boundary exists in (clamped..=upper].
        let mut idx = clamped + 1;
        while idx <= upper {
            assert!(!s.is_char_boundary(idx));
            idx += 1;
        }

        kani::cover!(off > s.len(), "offset beyond end of string");
        kani::cover!(clamped < upper, "offset inside multi-byte UTF-8 scalar");
    }

    #[kani::proof]
    #[kani::unwind(10)]
    fn verify_line_info_representative() {
        // Choose from 10 representative 0..=5-byte valid UTF-8 sources covering empty,
        // single-line, multi-line, trailing-newline, and 2/3/4-byte UTF-8 shapes,
        // verified across all symbolic `(start_off, end_off): (usize, usize)` offsets.
        let s: &str = match kani::any::<u8>() {
            0 => "",
            1 => "a",
            2 => "\n",
            3 => "a\nb",
            4 => "a\n\nb",
            5 => "쌍",
            6 => "쌍\na",
            7 => "a\n쌍",
            8 => "é\n",
            9 => "🦀a",
            _ => {
                kani::assume(false);
                unreachable!()
            }
        };
        let start_off: usize = kani::any();
        let end_off: usize = kani::any();

        let info = line_info(s, start_off);
        assert!(info.line >= 1);
        assert!(info.col >= 1);
        assert!(info.start_byte <= info.line_end);
        assert!(info.line_end <= s.len());
        assert!(s.is_char_boundary(info.start_byte));
        assert!(s.is_char_boundary(info.line_end));
        assert!(!info.line_text.as_bytes().contains(&b'\n'));

        // Verify the exact span-end clamping and caret calculation used by `format_with_source`
        let end_byte = clamp_char_boundary(s, end_off.clamp(info.start_byte, info.line_end));
        assert!(end_byte >= info.start_byte);
        assert!(end_byte <= info.line_end);
        assert!(s.is_char_boundary(end_byte));
        let caret_len = if end_byte > info.start_byte {
            count_utf8_chars(&s[info.start_byte..end_byte]).max(1)
        } else {
            1
        };
        assert!(caret_len >= 1);

        kani::cover!(info.line > 1, "multiline source");
        kani::cover!(end_off < start_off, "reversed span endpoints");
    }
}
