pub mod ast;
pub mod emit_wat;
pub mod lexer;
pub mod lower;
pub mod parser;
pub mod span;
pub mod typecheck;
pub mod types;

use span::{CompileError, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFileError {
    pub filename: String,
    pub source: String,
    pub error: CompileError,
}

impl SourceFileError {
    pub fn format(&self) -> String {
        self.error.format_with_source(&self.filename, &self.source)
    }
}

pub fn compile_to_wat(source: &str) -> Result<String, CompileError> {
    let program = parser::parse(source)?;
    let typed = typecheck::typecheck(&program)?;
    let lowered = lower::lower(&typed)?;
    Ok(emit_wat::emit_wat(&lowered))
}

/// Compiles one or more `(filename, source)` pairs as a single module,
/// preserving per-file source locations in diagnostics.
pub fn compile_sources_to_wat(sources: &[(&str, &str)]) -> Result<String, SourceFileError> {
    if sources.is_empty() {
        return Err(SourceFileError {
            filename: "<input>".to_string(),
            source: String::new(),
            error: CompileError::new("parse", "no input files provided", Span::default()),
        });
    }

    if sources.len() == 1 {
        let (filename, source) = sources[0];
        return compile_to_wat(source).map_err(|error| SourceFileError {
            filename: filename.to_string(),
            source: source.to_string(),
            error,
        });
    }

    // Parse each file individually first so syntax/EOF errors report their exact file.
    for &(filename, source) in sources {
        if let Err(error) = parser::parse(source) {
            return Err(SourceFileError {
                filename: filename.to_string(),
                source: source.to_string(),
                error,
            });
        }
    }

    // Concatenate sources with a newline separator and track byte ranges per file.
    let mut combined = String::new();
    let mut ranges: Vec<(&str, &str, usize, usize)> = Vec::with_capacity(sources.len());
    for (idx, &(filename, source)) in sources.iter().enumerate() {
        if idx > 0 {
            combined.push('\n');
        }
        let start = combined.len();
        combined.push_str(source);
        let end = combined.len();
        ranges.push((filename, source, start, end));
    }

    compile_to_wat(&combined).map_err(|mut error| {
        let target = if error.span == Span::default() {
            // Spanless module-level errors (e.g. missing `main`) attribute to the last file.
            ranges.last().copied().unwrap()
        } else {
            ranges
                .iter()
                .copied()
                .find(|&(_, _, start, end)| error.span.start >= start && error.span.start <= end)
                .unwrap_or_else(|| *ranges.last().unwrap())
        };
        let (filename, source, start, _end) = target;
        if error.span != Span::default() {
            let local_start = error.span.start.saturating_sub(start).min(source.len());
            let local_end = error.span.end.saturating_sub(start).min(source.len());
            error.span = Span::new(local_start, local_end);
        }
        SourceFileError {
            filename: filename.to_string(),
            source: source.to_string(),
            error,
        }
    })
}
