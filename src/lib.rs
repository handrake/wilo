pub mod ast;
pub mod emit_wat;
pub mod lexer;
pub mod lower;
pub mod macro_expand;
pub mod parser;
pub(crate) mod scope;
pub mod sexpr;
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

pub fn expand_to_source(source: &str) -> Result<String, CompileError> {
    let forms = sexpr::read(source)?;
    let expanded = macro_expand::expand(&forms)?;
    Ok(sexpr::format_program(&expanded))
}

pub fn compile_to_wat(source: &str) -> Result<String, CompileError> {
    let forms = sexpr::read(source)?;
    let expanded = macro_expand::expand(&forms)?;
    let program = parser::parse_sexprs(&expanded, source.len())?;
    let typed = typecheck::typecheck(&program)?;
    let lowered = lower::lower(&typed)?;
    Ok(emit_wat::emit_wat(&lowered))
}

/// Expands macros across one or more `(filename, source)` pairs and returns
/// pretty-printed expanded Wilo source, preserving per-file diagnostics.
pub fn expand_sources_to_source(sources: &[(&str, &str)]) -> Result<String, SourceFileError> {
    run_multi_source(sources, expand_to_source)
}

/// Compiles one or more `(filename, source)` pairs as a single module,
/// preserving per-file source locations in diagnostics.
pub fn compile_sources_to_wat(sources: &[(&str, &str)]) -> Result<String, SourceFileError> {
    run_multi_source(sources, compile_to_wat)
}

fn run_multi_source<F>(sources: &[(&str, &str)], f: F) -> Result<String, SourceFileError>
where
    F: Fn(&str) -> Result<String, CompileError>,
{
    if sources.is_empty() {
        return Err(SourceFileError {
            filename: "<input>".to_string(),
            source: String::new(),
            error: CompileError::new("parse", "no input files provided", Span::default()),
        });
    }

    if sources.len() == 1 {
        let (filename, source) = sources[0];
        return f(source).map_err(|error| SourceFileError {
            filename: filename.to_string(),
            source: source.to_string(),
            error,
        });
    }

    // Validate lexical and S-expression structure per file first so syntax/EOF errors
    // point directly to the offending file without preventing cross-file macro usage.
    for &(filename, source) in sources {
        if let Err(error) = sexpr::read(source) {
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

    f(&combined).map_err(|mut error| {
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
