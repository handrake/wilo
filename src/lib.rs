pub mod ast;
pub mod emit_wat;
pub mod lexer;
pub mod lower;
pub mod parser;
pub mod span;
pub mod typecheck;
pub mod types;

use span::CompileError;

pub fn compile_to_wat(source: &str) -> Result<String, CompileError> {
    let program = parser::parse(source)?;
    let typed = typecheck::typecheck(&program)?;
    let lowered = lower::lower(&typed)?;
    Ok(emit_wat::emit_wat(&lowered))
}
