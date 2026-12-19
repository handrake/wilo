pub mod contracts;
pub mod effects;
pub mod erase;
pub mod spec_check;

use std::collections::HashSet;
use std::fmt::{self, Write};
use std::path::PathBuf;

use crate::ast::EffectAnnotation;
use crate::span::{CompileError, Span};
use crate::typecheck::{Builtin, TypedExpr, TypedExprKind, TypedProgram};

/// Compilation and verification mode controlling how `src/verify/` processes `TypedProgram`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerifyMode {
    /// Strip all specs/contracts/ghost code before lowering (default for `wilo build`/`wilo run`).
    #[default]
    Erased,
    /// Lower executable `requires`/`ensures`/invariants to runtime assertions (RFC-14/17).
    CheckContracts { strict: bool },
    /// Run static verification and discharge obligations via SMT solver.
    Verify,
}

/// Options controlling `compile_to_wat_with_options` / `compile_sources_to_wat_with_options`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CompileOptions {
    pub verify_mode: VerifyMode,
}

/// External SMT solver backend selected by `wilo verify --solver`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolverKind {
    Z3,
    Cvc5,
    None,
}

impl SolverKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SolverKind::Z3 => "z3",
            SolverKind::Cvc5 => "cvc5",
            SolverKind::None => "none",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "z3" => Some(SolverKind::Z3),
            "cvc5" => Some(SolverKind::Cvc5),
            "none" => Some(SolverKind::None),
            _ => None,
        }
    }
}

impl fmt::Display for SolverKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Classification of a single static verification obligation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObligationKind {
    Precondition,
    Postcondition,
    DataInvariant,
    SafetyTrapFree,
    Assertion,
    Termination,
}

impl ObligationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ObligationKind::Precondition => "precondition",
            ObligationKind::Postcondition => "postcondition",
            ObligationKind::DataInvariant => "data_invariant",
            ObligationKind::SafetyTrapFree => "safety_trap_free",
            ObligationKind::Assertion => "assertion",
            ObligationKind::Termination => "termination",
        }
    }
}

impl fmt::Display for ObligationKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Verification outcome for a single obligation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyStatus {
    Verified,
    Failed { counterexample: Option<String> },
    Unknown { reason: String },
    Timeout,
    Skipped { reason: String },
}

impl VerifyStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            VerifyStatus::Verified => "verified",
            VerifyStatus::Failed { .. } => "failed",
            VerifyStatus::Unknown { .. } => "unknown",
            VerifyStatus::Timeout => "timeout",
            VerifyStatus::Skipped { .. } => "skipped",
        }
    }
}

/// Result record for one verification obligation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObligationResult {
    pub function: String,
    pub kind: ObligationKind,
    pub label: String,
    pub span: Span,
    pub status: VerifyStatus,
    pub elapsed_ms: u64,
}

/// Configuration for `verify_to_report` / `verify_sources` (`wilo verify`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyOptions {
    pub solver: SolverKind,
    pub timeout_ms: u64,
    pub rlimit: Option<u64>,
    pub functions: Vec<String>,
    pub emit_smt2: Option<PathBuf>,
}

impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            solver: SolverKind::None,
            timeout_ms: 5000,
            rlimit: None,
            functions: Vec::new(),
            emit_smt2: None,
        }
    }
}

/// Structured output of a `wilo verify` run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub solver: SolverKind,
    pub obligations: Vec<ObligationResult>,
}

impl VerifyReport {
    /// Returns the RFC-12 exit code for this verification report:
    /// - `0`: all obligations verified (or skipped with zero failures under `--solver none`)
    /// - `1`: one or more obligations failed
    /// - `3`: verification incomplete (`Unknown` or `Timeout`)
    pub fn exit_code(&self) -> i32 {
        let mut has_incomplete = false;
        for ob in &self.obligations {
            match ob.status {
                VerifyStatus::Failed { .. } => return 1,
                VerifyStatus::Unknown { .. } | VerifyStatus::Timeout => has_incomplete = true,
                VerifyStatus::Verified | VerifyStatus::Skipped { .. } => {}
            }
        }
        if has_incomplete { 3 } else { 0 }
    }

    pub fn counts(&self) -> VerifyCounts {
        let mut counts = VerifyCounts {
            total: self.obligations.len(),
            ..VerifyCounts::default()
        };
        for ob in &self.obligations {
            match ob.status {
                VerifyStatus::Verified => counts.verified += 1,
                VerifyStatus::Failed { .. } => counts.failed += 1,
                VerifyStatus::Unknown { .. } => counts.unknown += 1,
                VerifyStatus::Timeout => counts.timeout += 1,
                VerifyStatus::Skipped { .. } => counts.skipped += 1,
            }
        }
        counts
    }

    pub fn format_text(&self) -> String {
        let c = self.counts();
        let mut out = String::new();
        writeln!(
            out,
            "wilo verify (solver: {}): {} total ({} verified, {} failed, {} unknown, {} timeout, {} skipped)",
            self.solver, c.total, c.verified, c.failed, c.unknown, c.timeout, c.skipped
        )
        .unwrap();
        for ob in &self.obligations {
            match &ob.status {
                VerifyStatus::Verified => {
                    writeln!(
                        out,
                        "  [verified] {} :: {} ({})",
                        ob.function, ob.kind, ob.label
                    )
                    .unwrap();
                }
                VerifyStatus::Failed { counterexample } => {
                    writeln!(
                        out,
                        "  [failed]   {} :: {} ({})",
                        ob.function, ob.kind, ob.label
                    )
                    .unwrap();
                    if let Some(cex) = counterexample {
                        writeln!(out, "             counterexample: {cex}").unwrap();
                    }
                }
                VerifyStatus::Unknown { reason } => {
                    writeln!(
                        out,
                        "  [unknown]  {} :: {} ({}): {reason}",
                        ob.function, ob.kind, ob.label
                    )
                    .unwrap();
                }
                VerifyStatus::Timeout => {
                    writeln!(
                        out,
                        "  [timeout]  {} :: {} ({})",
                        ob.function, ob.kind, ob.label
                    )
                    .unwrap();
                }
                VerifyStatus::Skipped { reason } => {
                    writeln!(
                        out,
                        "  [skipped]  {} :: {} ({}): {reason}",
                        ob.function, ob.kind, ob.label
                    )
                    .unwrap();
                }
            }
        }
        out
    }

    pub fn format_json(&self) -> String {
        let c = self.counts();
        let mut out = String::new();
        out.push_str("{\n");
        writeln!(out, "  \"solver\": \"{}\",", self.solver).unwrap();
        writeln!(out, "  \"exit_code\": {},", self.exit_code()).unwrap();
        out.push_str("  \"summary\": {\n");
        writeln!(out, "    \"total\": {},", c.total).unwrap();
        writeln!(out, "    \"verified\": {},", c.verified).unwrap();
        writeln!(out, "    \"failed\": {},", c.failed).unwrap();
        writeln!(out, "    \"unknown\": {},", c.unknown).unwrap();
        writeln!(out, "    \"timeout\": {},", c.timeout).unwrap();
        writeln!(out, "    \"skipped\": {}", c.skipped).unwrap();
        out.push_str("  },\n");
        out.push_str("  \"obligations\": [");
        if !self.obligations.is_empty() {
            out.push('\n');
        }
        for (i, ob) in self.obligations.iter().enumerate() {
            out.push_str("    {\n");
            out.push_str("      \"function\": ");
            write_json_str(&mut out, &ob.function);
            out.push_str(",\n");
            writeln!(out, "      \"kind\": \"{}\",", ob.kind).unwrap();
            out.push_str("      \"label\": ");
            write_json_str(&mut out, &ob.label);
            out.push_str(",\n");
            writeln!(
                out,
                "      \"span\": {{ \"start\": {}, \"end\": {} }},",
                ob.span.start, ob.span.end
            )
            .unwrap();
            writeln!(out, "      \"status\": \"{}\",", ob.status.as_str()).unwrap();
            match &ob.status {
                VerifyStatus::Failed {
                    counterexample: Some(cex),
                } => {
                    out.push_str("      \"counterexample\": ");
                    write_json_str(&mut out, cex);
                    out.push_str(",\n");
                }
                VerifyStatus::Unknown { reason } | VerifyStatus::Skipped { reason } => {
                    out.push_str("      \"reason\": ");
                    write_json_str(&mut out, reason);
                    out.push_str(",\n");
                }
                _ => {}
            }
            writeln!(out, "      \"elapsed_ms\": {}", ob.elapsed_ms).unwrap();
            if i + 1 < self.obligations.len() {
                out.push_str("    },\n");
            } else {
                out.push_str("    }\n");
            }
        }
        if !self.obligations.is_empty() {
            out.push_str("  ]\n");
        } else {
            out.push_str("]\n");
        }
        out.push_str("}\n");
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VerifyCounts {
    pub total: usize,
    pub verified: usize,
    pub failed: usize,
    pub unknown: usize,
    pub timeout: usize,
    pub skipped: usize,
}

/// Runs frontend verification checks and prepares `TypedProgram` for lowering.
///
/// In `VerifyMode::Erased` (the default for `wilo build`/`wilo run`), all
/// specification-only constructs are erased via `erase::erase_program` so `src/lower/`
/// and `src/emit_wat/` emit zero verification overhead.
pub fn prepare_for_lowering(
    program: &mut TypedProgram,
    mode: VerifyMode,
) -> Result<(), CompileError> {
    let _summary = effects::check_effects(program)?;
    spec_check::check_specs(program)?;
    match mode {
        VerifyMode::CheckContracts { strict } => {
            contracts::instrument_contracts(program, strict)?;
            erase::erase_program(program);
            Ok(())
        }
        VerifyMode::Erased | VerifyMode::Verify => {
            erase::erase_program(program);
            Ok(())
        }
    }
}

/// Runs static verification over a typechecked `TypedProgram` and returns a `VerifyReport`.
pub fn verify_program(
    program: &TypedProgram,
    options: &VerifyOptions,
) -> Result<VerifyReport, CompileError> {
    let summary = effects::check_effects(program)?;
    spec_check::check_specs(program)?;
    let filter: Option<HashSet<&str>> = if options.functions.is_empty() {
        None
    } else {
        for name in &options.functions {
            if !program.defns.contains_key(name) {
                return Err(CompileError::new(
                    "verify",
                    format!("unknown function `{name}` passed to `--fn`"),
                    Span::default(),
                ));
            }
        }
        Some(options.functions.iter().map(String::as_str).collect())
    };

    let mut obligations = Vec::new();
    for fn_name in &program.defn_order {
        if let Some(ref allow) = filter {
            if !allow.contains(fn_name.as_str()) {
                continue;
            }
        }
        let defn = &program.defns[fn_name];
        if defn.effect == Some(EffectAnnotation::Total) && summary.recursive_defns.contains(fn_name)
        {
            obligations.push(ObligationResult {
                function: fn_name.clone(),
                kind: ObligationKind::Termination,
                label: "recursive `^total` function requires termination proof".to_string(),
                span: defn.span,
                status: phase1_obligation_status(options.solver),
                elapsed_ms: 0,
            });
        }
        for ens in &defn.contract.ensures {
            for e in &ens.exprs {
                obligations.push(ObligationResult {
                    function: fn_name.clone(),
                    kind: ObligationKind::Postcondition,
                    label: "ensures".to_string(),
                    span: e.span,
                    status: phase1_obligation_status(options.solver),
                    elapsed_ms: 0,
                });
            }
        }
        for expr in &defn.body {
            collect_expr_obligations(program, fn_name, expr, options.solver, &mut obligations);
        }
    }

    Ok(VerifyReport {
        solver: options.solver,
        obligations,
    })
}

fn phase1_obligation_status(solver: SolverKind) -> VerifyStatus {
    match solver {
        SolverKind::None => VerifyStatus::Skipped {
            reason: "SMT backend not yet enabled".to_string(),
        },
        SolverKind::Z3 | SolverKind::Cvc5 => VerifyStatus::Unknown {
            reason: format!("SMT backend `{solver}` not yet implemented (planned for RFC-20)"),
        },
    }
}

fn collect_expr_obligations(
    program: &TypedProgram,
    fn_name: &str,
    expr: &TypedExpr,
    solver: SolverKind,
    out: &mut Vec<ObligationResult>,
) {
    match &expr.kind {
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::StrLit(_)
        | TypedExprKind::NilLit
        | TypedExprKind::LocalVar(_)
        | TypedExprKind::DefnRef { .. }
        | TypedExprKind::SpecRef { .. }
        | TypedExprKind::BuiltinRef { .. }
        | TypedExprKind::RecordCtorRef { .. }
        | TypedExprKind::VariantCtorRef { .. } => {}
        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) | TypedExprKind::Do(elems) => {
            for e in elems {
                collect_expr_obligations(program, fn_name, e, solver, out);
            }
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            collect_expr_obligations(program, fn_name, target, solver, out);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_expr_obligations(program, fn_name, scrutinee, solver, out);
            for arm in arms {
                for e in &arm.body {
                    collect_expr_obligations(program, fn_name, e, solver, out);
                }
            }
        }
        TypedExprKind::Let { bindings, body } => {
            for (_, _, val) in bindings {
                collect_expr_obligations(program, fn_name, val, solver, out);
            }
            for e in body {
                collect_expr_obligations(program, fn_name, e, solver, out);
            }
        }
        TypedExprKind::LetRec { bindings, body } => {
            for b in bindings {
                for ens in &b.contract.ensures {
                    for e in &ens.exprs {
                        out.push(ObligationResult {
                            function: fn_name.to_string(),
                            kind: ObligationKind::Postcondition,
                            label: format!("letrec `{}` ensures", b.name),
                            span: e.span,
                            status: phase1_obligation_status(solver),
                            elapsed_ms: 0,
                        });
                    }
                }
                for e in &b.body {
                    collect_expr_obligations(program, fn_name, e, solver, out);
                }
            }
            for e in body {
                collect_expr_obligations(program, fn_name, e, solver, out);
            }
        }
        TypedExprKind::Fn { body, .. } => {
            for e in body {
                collect_expr_obligations(program, fn_name, e, solver, out);
            }
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_expr_obligations(program, fn_name, cond, solver, out);
            collect_expr_obligations(program, fn_name, then_br, solver, out);
            collect_expr_obligations(program, fn_name, else_br, solver, out);
        }
        TypedExprKind::Call { callee, args } => {
            collect_expr_obligations(program, fn_name, callee, solver, out);
            for arg in args {
                collect_expr_obligations(program, fn_name, arg, solver, out);
            }
            match &callee.kind {
                TypedExprKind::DefnRef { name, .. } => {
                    if let Some(target) = program.defns.get(name) {
                        for _ in &target.contract.requires {
                            out.push(ObligationResult {
                                function: fn_name.to_string(),
                                kind: ObligationKind::Precondition,
                                label: format!("requires of `{name}`"),
                                span: expr.span,
                                status: phase1_obligation_status(solver),
                                elapsed_ms: 0,
                            });
                        }
                    }
                }
                TypedExprKind::RecordCtorRef { record_name, .. } => {
                    if let Some(rec) = program.records.get(record_name) {
                        for inv in &rec.invariants {
                            for e in &inv.exprs {
                                out.push(ObligationResult {
                                    function: fn_name.to_string(),
                                    kind: ObligationKind::DataInvariant,
                                    label: format!("invariant of `defrecord {record_name}`"),
                                    span: expr.span.merge(e.span),
                                    status: phase1_obligation_status(solver),
                                    elapsed_ms: 0,
                                });
                            }
                        }
                    }
                }
                TypedExprKind::VariantCtorRef {
                    adt_name,
                    variant_idx,
                    variant_name,
                    ..
                } => {
                    if let Some(adt) = program.adts.get(adt_name) {
                        if let Some(inv) = &adt.variants[*variant_idx].invariant {
                            for e in &inv.exprs {
                                out.push(ObligationResult {
                                    function: fn_name.to_string(),
                                    kind: ObligationKind::DataInvariant,
                                    label: format!(
                                        "invariant of variant `{adt_name}.{variant_name}`"
                                    ),
                                    span: expr.span.merge(e.span),
                                    status: phase1_obligation_status(solver),
                                    elapsed_ms: 0,
                                });
                            }
                        }
                        for inv in &adt.invariants {
                            for e in &inv.exprs {
                                out.push(ObligationResult {
                                    function: fn_name.to_string(),
                                    kind: ObligationKind::DataInvariant,
                                    label: format!("invariant of `deftype {adt_name}`"),
                                    span: expr.span.merge(e.span),
                                    status: phase1_obligation_status(solver),
                                    elapsed_ms: 0,
                                });
                            }
                        }
                    }
                }
                TypedExprKind::BuiltinRef { builtin, .. } => {
                    let label = match builtin {
                        Builtin::Assert => Some("assert"),
                        Builtin::Unreachable => Some("unreachable"),
                        _ => None,
                    };
                    if let Some(label) = label {
                        out.push(ObligationResult {
                            function: fn_name.to_string(),
                            kind: ObligationKind::Assertion,
                            label: label.to_string(),
                            span: expr.span,
                            status: phase1_obligation_status(solver),
                            elapsed_ms: 0,
                        });
                    }
                }
                _ => {}
            }
        }
        TypedExprKind::Implies { lhs, rhs } | TypedExprKind::Iff { lhs, rhs } => {
            collect_expr_obligations(program, fn_name, lhs, solver, out);
            collect_expr_obligations(program, fn_name, rhs, solver, out);
        }
        TypedExprKind::Forall { body, .. }
        | TypedExprKind::Exists { body, .. }
        | TypedExprKind::Ghost(body) => {
            collect_expr_obligations(program, fn_name, body, solver, out);
        }
        TypedExprKind::LetGhost { bindings, body } => {
            for (_, _, val) in bindings {
                collect_expr_obligations(program, fn_name, val, solver, out);
            }
            for e in body {
                collect_expr_obligations(program, fn_name, e, solver, out);
            }
        }
    }
}

fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                write!(out, "\\u{:04x}", c as u32).unwrap();
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_exit_codes_follow_rfc12_contract() {
        let empty = VerifyReport {
            solver: SolverKind::None,
            obligations: vec![],
        };
        assert_eq!(empty.exit_code(), 0);

        let skipped = VerifyReport {
            solver: SolverKind::None,
            obligations: vec![ObligationResult {
                function: "main".into(),
                kind: ObligationKind::Assertion,
                label: "assert".into(),
                span: Span::new(0, 10),
                status: VerifyStatus::Skipped {
                    reason: "SMT backend not yet enabled".into(),
                },
                elapsed_ms: 0,
            }],
        };
        assert_eq!(skipped.exit_code(), 0);

        let unknown = VerifyReport {
            solver: SolverKind::Z3,
            obligations: vec![ObligationResult {
                function: "main".into(),
                kind: ObligationKind::Assertion,
                label: "assert".into(),
                span: Span::new(0, 10),
                status: VerifyStatus::Unknown {
                    reason: "incomplete".into(),
                },
                elapsed_ms: 0,
            }],
        };
        assert_eq!(unknown.exit_code(), 3);

        let failed_beats_unknown = VerifyReport {
            solver: SolverKind::Z3,
            obligations: vec![
                unknown.obligations[0].clone(),
                ObligationResult {
                    function: "f".into(),
                    kind: ObligationKind::Postcondition,
                    label: "ensures".into(),
                    span: Span::new(10, 20),
                    status: VerifyStatus::Failed {
                        counterexample: Some("x = -1".into()),
                    },
                    elapsed_ms: 4,
                },
            ],
        };
        assert_eq!(failed_beats_unknown.exit_code(), 1);
    }

    #[test]
    fn report_json_escapes_special_characters() {
        let report = VerifyReport {
            solver: SolverKind::None,
            obligations: vec![ObligationResult {
                function: "f".into(),
                kind: ObligationKind::Assertion,
                label: "quote \" and \\ slash\nline".into(),
                span: Span::new(1, 5),
                status: VerifyStatus::Failed {
                    counterexample: Some("s = \"hi\"\t".into()),
                },
                elapsed_ms: 2,
            }],
        };
        let json = report.format_json();
        assert!(json.contains("\"label\": \"quote \\\" and \\\\ slash\\nline\""));
        assert!(json.contains("\"counterexample\": \"s = \\\"hi\\\"\\t\""));
        assert!(json.contains("\"exit_code\": 1"));
    }
}
