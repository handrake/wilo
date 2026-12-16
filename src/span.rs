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
        let (line, col, line_text) = line_col(source, self.span.start);
        let caret_len = self.span.end.saturating_sub(self.span.start).max(1);
        let max_caret = line_text.len().saturating_sub(col.saturating_sub(1)).max(1);
        let carets = "^".repeat(caret_len.min(max_caret));
        format!(
            "{}:{}:{}: {} error: {}\n  |\n{:>3} | {}\n  | {}{}",
            filename,
            line,
            col,
            self.stage,
            self.message,
            line,
            line_text,
            " ".repeat(col.saturating_sub(1)),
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

fn line_col(source: &str, byte_offset: usize) -> (usize, usize, &str) {
    let clamped = byte_offset.min(source.len());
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
    (line, col, &source[line_start..line_end])
}
