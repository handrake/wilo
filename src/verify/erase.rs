use crate::typecheck::TypedProgram;

/// Erases all specification-only constructs from `TypedProgram` prior to lowering.
///
/// Architectural invariant (RFC-12): `src/lower/` and `src/emit_wat/` never inspect
/// contracts, data invariants, `defspec` items, logical connectives, mathematical `int`,
/// or `ghost` / `let-ghost` bindings. Subsequent Phase 1 RFCs (RFC-14 through RFC-17)
/// strip their respective specification fields here so default `VerifyMode::Erased`
/// builds emit byte-for-byte identical `.wat` output.
pub fn erase_program(_program: &mut TypedProgram) {}
