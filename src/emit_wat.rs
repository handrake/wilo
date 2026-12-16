use std::collections::HashSet;
use std::fmt::Write;

use crate::lower::{
    FuncId, LocalId, LoweredExpr, LoweredExprKind, LoweredFunc, LoweredModule, SigId, WasmValType,
};
use crate::typecheck::Builtin;
use crate::types::ConcreteType;

pub fn emit_wat(module: &LoweredModule) -> String {
    let mut emitter = WatEmitter {
        module,
        out: String::new(),
    };
    emitter.emit_module();
    emitter.out
}

struct WatEmitter<'a> {
    module: &'a LoweredModule,
    out: String,
}

impl<'a> WatEmitter<'a> {
    fn emit_module(&mut self) {
        self.out.push_str("(module\n");

        // 1. WasmGC closure rec groups (base closure struct + typed function signature)
        for sig in &self.module.closure_sigs {
            let sid = sig.id.0;
            writeln!(self.out, "  (rec").unwrap();
            writeln!(
                self.out,
                "    (type $clo_{sid} (sub (struct (field $code (ref $fn_{sid})))))"
            )
            .unwrap();
            write!(
                self.out,
                "    (type $fn_{sid} (func (param (ref $clo_{sid}))"
            )
            .unwrap();
            for p in &sig.params {
                write!(self.out, " (param {})", format_val_type(*p)).unwrap();
            }
            if let Some(r) = sig.ret {
                write!(self.out, " (result {})", format_val_type(r)).unwrap();
            }
            writeln!(self.out, "))").unwrap();
            writeln!(self.out, "  )").unwrap();
        }

        // 2. Concrete closure subtypes
        for sub in &self.module.closure_subtypes {
            let sub_id = sub.id.0;
            let sid = sub.sig_id.0;
            write!(
                self.out,
                "  (type $clo_sub_{sub_id} (sub final $clo_{sid} (struct (field $code (ref $fn_{sid}))"
            )
            .unwrap();
            for (i, field_ty) in sub.fields.iter().enumerate() {
                write!(self.out, " (field $cap{i} {})", format_val_type(*field_ty)).unwrap();
            }
            writeln!(self.out, ")))").unwrap();
        }

        if !self.module.closure_sigs.is_empty() {
            self.out.push('\n');
        }

        // 3. WASI Preview 1 imports + scratch linear memory for I/O and clock
        self.out.push_str(
            "  (import \"wasi_snapshot_preview1\" \"fd_write\"\n\
             \x20   (func $fd_write (param i32 i32 i32 i32) (result i32)))\n\
             \x20 (import \"wasi_snapshot_preview1\" \"clock_time_get\"\n\
             \x20   (func $clock_time_get (param i32 i64 i32) (result i32)))\n\
             \x20 (memory (export \"memory\") 1)\n\n",
        );

        // 4. Declarative element segment for all functions referenced by `ref.func`
        if !self.module.declared_funcs.is_empty() {
            self.out.push_str("  (elem declare func");
            for fid in &self.module.declared_funcs {
                write!(self.out, " {}", self.func_wat_name(*fid)).unwrap();
            }
            self.out.push_str(")\n\n");
        }

        // 5. Built-in runtime shims (`print-char`, `print-i64`, `clock-ns`)
        // Scratch linear memory layout (1 page):
        //   0..3   : iov.buf
        //   4..7   : iov.len
        //   8      : scratch byte for `$print_char`
        //   12..15 : nwritten out-param for `fd_write`
        //   16..23 : 8-byte aligned timestamp out-param for `$clock_ns`
        //   32..63 : decimal digit buffer for `$print_i64` (up to 20 bytes, written backwards from 64)
        self.out.push_str(
            "  (func $print_char (param $c i32)\n\
             \x20   (i32.store (i32.const 0) (i32.const 8))\n\
             \x20   (i32.store (i32.const 4) (i32.const 1))\n\
             \x20   (i32.store8 (i32.const 8) (local.get $c))\n\
             \x20   (drop (call $fd_write\n\
             \x20     (i32.const 1)\n\
             \x20     (i32.const 0)\n\
             \x20     (i32.const 1)\n\
             \x20     (i32.const 12))))\n\n\
             \x20 (func $print_i64 (param $n i64)\n\
             \x20   (local $neg i32)\n\
             \x20   (local $u i64)\n\
             \x20   (local $pos i32)\n\
             \x20   (if (i64.lt_s (local.get $n) (i64.const 0))\n\
             \x20     (then\n\
             \x20       (local.set $neg (i32.const 1))\n\
             \x20       (local.set $u (i64.sub (i64.const 0) (local.get $n))))\n\
             \x20     (else\n\
             \x20       (local.set $u (local.get $n))))\n\
             \x20   (local.set $pos (i32.const 64))\n\
             \x20   (if (i64.eqz (local.get $u))\n\
             \x20     (then\n\
             \x20       (local.set $pos (i32.sub (local.get $pos) (i32.const 1)))\n\
             \x20       (i32.store8 (local.get $pos) (i32.const 48)))\n\
             \x20     (else\n\
             \x20       (block $done\n\
             \x20         (loop $digits\n\
             \x20           (br_if $done (i64.eqz (local.get $u)))\n\
             \x20           (local.set $pos (i32.sub (local.get $pos) (i32.const 1)))\n\
             \x20           (i32.store8\n\
             \x20             (local.get $pos)\n\
             \x20             (i32.add (i32.const 48) (i32.wrap_i64 (i64.rem_u (local.get $u) (i64.const 10)))))\n\
             \x20           (local.set $u (i64.div_u (local.get $u) (i64.const 10)))\n\
             \x20           (br $digits)))))\n\
             \x20   (if (local.get $neg)\n\
             \x20     (then\n\
             \x20       (local.set $pos (i32.sub (local.get $pos) (i32.const 1)))\n\
             \x20       (i32.store8 (local.get $pos) (i32.const 45))))\n\
             \x20   (i32.store (i32.const 0) (local.get $pos))\n\
             \x20   (i32.store (i32.const 4) (i32.sub (i32.const 64) (local.get $pos)))\n\
             \x20   (drop (call $fd_write\n\
             \x20     (i32.const 1)\n\
             \x20     (i32.const 0)\n\
             \x20     (i32.const 1)\n\
             \x20     (i32.const 12))))\n\n\
             \x20 (func $clock_ns (result i64)\n\
             \x20   (drop (call $clock_time_get\n\
             \x20     (i32.const 1)\n\
             \x20     (i64.const 1)\n\
             \x20     (i32.const 16)))\n\
             \x20   (i64.load (i32.const 16)))\n\n",
        );

        // 6. All monomorphized / lifted functions
        for func in &self.module.funcs {
            self.emit_func(func);
            self.out.push('\n');
        }

        // 7. WASI `_start` entrypoint
        writeln!(
            self.out,
            "  (func (export \"_start\")\n    call {})",
            self.func_wat_name(self.module.main_func)
        )
        .unwrap();

        self.out.push_str(")\n");
    }

    fn func_wat_name(&self, id: FuncId) -> String {
        format!("$f{}_{}", id.0, self.module.funcs[id.0].name)
    }

    fn emit_func(&mut self, func: &LoweredFunc) {
        let fname = self.func_wat_name(func.id);
        write!(self.out, "  (func {fname}").unwrap();

        if let Some(env) = &func.env {
            write!(
                self.out,
                " (type $fn_{}) (param $l{} (ref $clo_{}))",
                env.sig_id.0, env.env_local.0, env.sig_id.0
            )
            .unwrap();
        }

        for (lid, ty) in &func.params {
            write!(self.out, " (param $l{} {})", lid.0, format_val_type(*ty)).unwrap();
        }
        if let Some(ret) = func.ret {
            write!(self.out, " (result {})", format_val_type(ret)).unwrap();
        }
        self.out.push('\n');

        let mut nullable_locals = HashSet::new();
        for (lid, ty) in &func.locals {
            if matches!(ty, WasmValType::ClosureRef(_)) {
                nullable_locals.insert(*lid);
            }
            writeln!(
                self.out,
                "    (local $l{} {})",
                lid.0,
                format_local_type(*ty)
            )
            .unwrap();
        }

        self.emit_seq(&func.body, true, &nullable_locals, 4);
        self.out.push_str("  )\n");
    }

    fn emit_seq(
        &mut self,
        exprs: &[LoweredExpr],
        in_tail: bool,
        nullable_locals: &HashSet<LocalId>,
        indent: usize,
    ) {
        if exprs.is_empty() {
            return;
        }
        let last = exprs.len() - 1;
        for (idx, expr) in exprs.iter().enumerate() {
            let is_last = idx == last;
            self.emit_expr(expr, in_tail && is_last, nullable_locals, indent);
            if !is_last && expr.wasm_ty.is_some() {
                self.indent(indent);
                self.out.push_str("drop\n");
            }
        }
    }

    fn emit_expr(
        &mut self,
        expr: &LoweredExpr,
        in_tail: bool,
        nullable_locals: &HashSet<LocalId>,
        indent: usize,
    ) {
        match &expr.kind {
            LoweredExprKind::Unit => {}
            LoweredExprKind::I32Const(v) => {
                self.indent(indent);
                writeln!(self.out, "i32.const {v}").unwrap();
            }
            LoweredExprKind::I64Const(v) => {
                self.indent(indent);
                writeln!(self.out, "i64.const {v}").unwrap();
            }
            LoweredExprKind::F32Const(v) => {
                self.indent(indent);
                writeln!(self.out, "f32.const {}", format_f32(*v)).unwrap();
            }
            LoweredExprKind::F64Const(v) => {
                self.indent(indent);
                writeln!(self.out, "f64.const {}", format_f64(*v)).unwrap();
            }
            LoweredExprKind::LocalGet(lid) => {
                self.indent(indent);
                writeln!(self.out, "local.get $l{}", lid.0).unwrap();
                if nullable_locals.contains(lid) {
                    self.indent(indent);
                    self.out.push_str("ref.as_non_null\n");
                }
            }
            LoweredExprKind::LoadCapture {
                env_local,
                subtype_id,
                field_index,
            } => {
                self.indent(indent);
                writeln!(self.out, "local.get $l{}", env_local.0).unwrap();
                self.indent(indent);
                writeln!(self.out, "ref.cast (ref $clo_sub_{})", subtype_id.0).unwrap();
                self.indent(indent);
                writeln!(
                    self.out,
                    "struct.get $clo_sub_{} $cap{}",
                    subtype_id.0,
                    field_index - 1
                )
                .unwrap();
            }
            LoweredExprKind::Let { bindings, body } => {
                for (lid_opt, init) in bindings {
                    self.emit_expr(init, false, nullable_locals, indent);
                    if let Some(lid) = lid_opt {
                        self.indent(indent);
                        writeln!(self.out, "local.set $l{}", lid.0).unwrap();
                    }
                }
                self.emit_seq(body, in_tail, nullable_locals, indent);
            }
            LoweredExprKind::If {
                cond,
                then_br,
                else_br,
            } => {
                self.emit_expr(cond, false, nullable_locals, indent);
                self.indent(indent);
                if let Some(res) = expr.wasm_ty {
                    writeln!(self.out, "if (result {})", format_val_type(res)).unwrap();
                } else {
                    self.out.push_str("if\n");
                }
                self.emit_expr(then_br, in_tail, nullable_locals, indent + 2);
                self.indent(indent);
                self.out.push_str("else\n");
                self.emit_expr(else_br, in_tail, nullable_locals, indent + 2);
                self.indent(indent);
                self.out.push_str("end\n");
            }
            LoweredExprKind::Do(exprs) => {
                self.emit_seq(exprs, in_tail, nullable_locals, indent);
            }
            LoweredExprKind::BuiltinOp {
                builtin,
                operand_ty,
                args,
            } => {
                self.emit_builtin(*builtin, operand_ty, args, in_tail, nullable_locals, indent);
            }
            LoweredExprKind::CallDirect { func_id, args } => {
                for arg in args {
                    self.emit_expr(arg, false, nullable_locals, indent);
                }
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} {}", self.func_wat_name(*func_id)).unwrap();
            }
            LoweredExprKind::CallClosure {
                sig_id,
                callee,
                callee_local,
                args,
            } => {
                // Evaluate closure expression once into scratch local
                self.emit_expr(callee, false, nullable_locals, indent);
                self.indent(indent);
                writeln!(self.out, "local.set $l{}", callee_local.0).unwrap();

                // Arg 0: $env
                self.indent(indent);
                writeln!(self.out, "local.get $l{}", callee_local.0).unwrap();
                self.indent(indent);
                self.out.push_str("ref.as_non_null\n");

                // Remaining user args
                for arg in args {
                    self.emit_expr(arg, false, nullable_locals, indent);
                }

                // Function reference from closure field 0 (`$code`)
                self.indent(indent);
                writeln!(self.out, "local.get $l{}", callee_local.0).unwrap();
                self.indent(indent);
                self.out.push_str("ref.as_non_null\n");
                self.indent(indent);
                writeln!(self.out, "struct.get $clo_{} $code", sig_id.0).unwrap();

                // Invoke closure
                self.indent(indent);
                let op = if in_tail {
                    "return_call_ref"
                } else {
                    "call_ref"
                };
                writeln!(self.out, "{op} $fn_{}", sig_id.0).unwrap();
            }
            LoweredExprKind::MakeClosure {
                subtype_id,
                func_id,
                captures,
            } => {
                self.indent(indent);
                writeln!(self.out, "ref.func {}", self.func_wat_name(*func_id)).unwrap();
                for cap in captures {
                    self.emit_expr(cap, false, nullable_locals, indent);
                }
                self.indent(indent);
                writeln!(self.out, "struct.new $clo_sub_{}", subtype_id.0).unwrap();
            }
        }
    }

    fn emit_builtin(
        &mut self,
        builtin: Builtin,
        operand_ty: &ConcreteType,
        args: &[LoweredExpr],
        in_tail: bool,
        nullable_locals: &HashSet<LocalId>,
        indent: usize,
    ) {
        match builtin {
            Builtin::PrintChar => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $print_char").unwrap();
            }
            Builtin::PrintI64 => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $print_i64").unwrap();
            }
            Builtin::ClockNs => {
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $clock_ns").unwrap();
            }
            Builtin::Assert => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                self.out.push_str("i32.eqz\n");
                self.indent(indent);
                self.out.push_str("if\n");
                self.indent(indent + 2);
                self.out.push_str("unreachable\n");
                self.indent(indent);
                self.out.push_str("end\n");
            }
            Builtin::Not => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                self.out.push_str("i32.eqz\n");
            }
            Builtin::Neg => match operand_ty {
                ConcreteType::I32 => {
                    self.indent(indent);
                    self.out.push_str("i32.const 0\n");
                    self.emit_expr(&args[0], false, nullable_locals, indent);
                    self.indent(indent);
                    self.out.push_str("i32.sub\n");
                }
                ConcreteType::I64 => {
                    self.indent(indent);
                    self.out.push_str("i64.const 0\n");
                    self.emit_expr(&args[0], false, nullable_locals, indent);
                    self.indent(indent);
                    self.out.push_str("i64.sub\n");
                }
                ConcreteType::F32 => {
                    self.emit_expr(&args[0], false, nullable_locals, indent);
                    self.indent(indent);
                    self.out.push_str("f32.neg\n");
                }
                ConcreteType::F64 => {
                    self.emit_expr(&args[0], false, nullable_locals, indent);
                    self.indent(indent);
                    self.out.push_str("f64.neg\n");
                }
                _ => unreachable!("invalid operand type for neg"),
            },
            Builtin::Eq | Builtin::Ne if *operand_ty == ConcreteType::Unit => {
                // Evaluate both operands for side effects; two units are always equal
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                let val = if builtin == Builtin::Eq { 1 } else { 0 };
                writeln!(self.out, "i32.const {val}").unwrap();
            }
            _ => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                let instr = match (builtin, operand_ty) {
                    (Builtin::Add, ConcreteType::I32) => "i32.add",
                    (Builtin::Add, ConcreteType::I64) => "i64.add",
                    (Builtin::Add, ConcreteType::F32) => "f32.add",
                    (Builtin::Add, ConcreteType::F64) => "f64.add",

                    (Builtin::Sub, ConcreteType::I32) => "i32.sub",
                    (Builtin::Sub, ConcreteType::I64) => "i64.sub",
                    (Builtin::Sub, ConcreteType::F32) => "f32.sub",
                    (Builtin::Sub, ConcreteType::F64) => "f64.sub",

                    (Builtin::Mul, ConcreteType::I32) => "i32.mul",
                    (Builtin::Mul, ConcreteType::I64) => "i64.mul",
                    (Builtin::Mul, ConcreteType::F32) => "f32.mul",
                    (Builtin::Mul, ConcreteType::F64) => "f64.mul",

                    (Builtin::Div, ConcreteType::I32) => "i32.div_s",
                    (Builtin::Div, ConcreteType::I64) => "i64.div_s",
                    (Builtin::Div, ConcreteType::F32) => "f32.div",
                    (Builtin::Div, ConcreteType::F64) => "f64.div",

                    (Builtin::Rem, ConcreteType::I32) => "i32.rem_s",
                    (Builtin::Rem, ConcreteType::I64) => "i64.rem_s",

                    (Builtin::Eq, ConcreteType::I32 | ConcreteType::Bool | ConcreteType::Char) => {
                        "i32.eq"
                    }
                    (Builtin::Eq, ConcreteType::I64) => "i64.eq",
                    (Builtin::Eq, ConcreteType::F32) => "f32.eq",
                    (Builtin::Eq, ConcreteType::F64) => "f64.eq",

                    (Builtin::Ne, ConcreteType::I32 | ConcreteType::Bool | ConcreteType::Char) => {
                        "i32.ne"
                    }
                    (Builtin::Ne, ConcreteType::I64) => "i64.ne",
                    (Builtin::Ne, ConcreteType::F32) => "f32.ne",
                    (Builtin::Ne, ConcreteType::F64) => "f64.ne",

                    (Builtin::Lt, ConcreteType::I32) => "i32.lt_s",
                    (Builtin::Lt, ConcreteType::Char) => "i32.lt_u",
                    (Builtin::Lt, ConcreteType::I64) => "i64.lt_s",
                    (Builtin::Lt, ConcreteType::F32) => "f32.lt",
                    (Builtin::Lt, ConcreteType::F64) => "f64.lt",

                    (Builtin::Le, ConcreteType::I32) => "i32.le_s",
                    (Builtin::Le, ConcreteType::Char) => "i32.le_u",
                    (Builtin::Le, ConcreteType::I64) => "i64.le_s",
                    (Builtin::Le, ConcreteType::F32) => "f32.le",
                    (Builtin::Le, ConcreteType::F64) => "f64.le",

                    (Builtin::Gt, ConcreteType::I32) => "i32.gt_s",
                    (Builtin::Gt, ConcreteType::Char) => "i32.gt_u",
                    (Builtin::Gt, ConcreteType::I64) => "i64.gt_s",
                    (Builtin::Gt, ConcreteType::F32) => "f32.gt",
                    (Builtin::Gt, ConcreteType::F64) => "f64.gt",

                    (Builtin::Ge, ConcreteType::I32) => "i32.ge_s",
                    (Builtin::Ge, ConcreteType::Char) => "i32.ge_u",
                    (Builtin::Ge, ConcreteType::I64) => "i64.ge_s",
                    (Builtin::Ge, ConcreteType::F32) => "f32.ge",
                    (Builtin::Ge, ConcreteType::F64) => "f64.ge",

                    _ => unreachable!("unsupported builtin {builtin:?} for {operand_ty}"),
                };
                self.indent(indent);
                writeln!(self.out, "{instr}").unwrap();
            }
        }
    }

    fn indent(&mut self, n: usize) {
        for _ in 0..n {
            self.out.push(' ');
        }
    }
}

fn format_val_type(ty: WasmValType) -> String {
    match ty {
        WasmValType::I32 => "i32".into(),
        WasmValType::I64 => "i64".into(),
        WasmValType::F32 => "f32".into(),
        WasmValType::F64 => "f64".into(),
        WasmValType::ClosureRef(SigId(id)) => format!("(ref $clo_{id})"),
    }
}

fn format_local_type(ty: WasmValType) -> String {
    match ty {
        WasmValType::I32 => "i32".into(),
        WasmValType::I64 => "i64".into(),
        WasmValType::F32 => "f32".into(),
        WasmValType::F64 => "f64".into(),
        WasmValType::ClosureRef(SigId(id)) => format!("(ref null $clo_{id})"),
    }
}

fn format_f32(v: f32) -> String {
    if v.is_nan() {
        "nan".into()
    } else if v == f32::INFINITY {
        "inf".into()
    } else if v == f32::NEG_INFINITY {
        "-inf".into()
    } else {
        format!("{v:?}")
    }
}

fn format_f64(v: f64) -> String {
    if v.is_nan() {
        "nan".into()
    } else if v == f64::INFINITY {
        "inf".into()
    } else if v == f64::NEG_INFINITY {
        "-inf".into()
    } else {
        format!("{v:?}")
    }
}
