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
}

impl CompileError {
    pub fn new(stage: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            stage,
            message: message.into(),
            span,
        }
    }

    pub fn format_with_source(&self, filename: &str, source: &str) -> String {
        let info = line_info(source, self.span.start);
        let end_byte =
            clamp_char_boundary(source, self.span.end.clamp(info.start_byte, info.line_end));
        let caret_len = if end_byte > info.start_byte {
            source[info.start_byte..end_byte].chars().count().max(1)
        } else {
            1
        };
        let carets = "^".repeat(caret_len);
        format!(
            "{}:{}:{}: {} error: {}\n  |\n{:>3} | {}\n  | {}{}",
            filename,
            info.line,
            info.col,
            self.stage,
            self.message,
            info.line,
            info.line_text,
            " ".repeat(info.col.saturating_sub(1)),
            carets
        )
    }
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

fn line_info(source: &str, byte_offset: usize) -> LineInfo<'_> {
    let clamped = clamp_char_boundary(source, byte_offset);
    let mut line = 1;
    let mut line_start = 0;
    for (idx, ch) in source.char_indices() {
        if idx >= clamped {
            break;
        }
        if ch == '\n' {
            line += 1;
            line_start = idx + 1;
        }
    }
    let line_end = source[line_start..]
        .find('\n')
        .map(|off| line_start + off)
        .unwrap_or(source.len());
    let col = source[line_start..clamped].chars().count() + 1;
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
