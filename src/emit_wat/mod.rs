mod expr;
mod runtime;
mod types;

use std::collections::HashSet;
use std::fmt::Write;

use crate::lower::{FuncId, LoweredFunc, LoweredModule};
use crate::types::sanitize_wat_ident;

use self::types::{format_local_type, format_val_type, format_wat_bytes};

pub fn emit_wat(module: &LoweredModule) -> String {
    let mut emitter = WatEmitter {
        module,
        out: String::new(),
        label_counter: 0,
    };
    emitter.emit_module();
    emitter.out
}

pub(super) struct WatEmitter<'a> {
    pub(super) module: &'a LoweredModule,
    pub(super) out: String,
    pub(super) label_counter: usize,
}

impl<'a> WatEmitter<'a> {
    pub(super) fn next_label(&mut self) -> usize {
        let id = self.label_counter;
        self.label_counter += 1;
        id
    }

    fn emit_module(&mut self) {
        self.out.push_str("(module\n");

        self.emit_types();
        self.emit_wasi_prelude();

        // 2b. Interned string literal globals (initialized once in `_start`)
        if !self.module.string_literals.is_empty() {
            for idx in 0..self.module.string_literals.len() {
                writeln!(
                    self.out,
                    "  (global $g_str_{idx} (mut (ref null $str)) (ref.null $str))"
                )
                .unwrap();
            }
            self.out.push('\n');
        }

        // 3. Declarative element segment for all functions referenced by `ref.func`
        if !self.module.declared_funcs.is_empty() {
            self.out.push_str("  (elem declare func");
            for fid in &self.module.declared_funcs {
                write!(self.out, " {}", self.func_wat_name(*fid)).unwrap();
            }
            self.out.push_str(")\n\n");
        }

        self.emit_runtime_shims();

        // 4b. Optional UTF-8 string runtime helpers
        if self.module.uses_strings {
            self.emit_string_helpers();
        }

        // 4b'. Optional `bytes` and `bytes-builder` runtime helpers
        if self.module.uses_bytes {
            self.emit_bytes_helpers();
        }
        if self.module.uses_bytes && self.module.uses_strings {
            self.emit_bytes_str_helpers();
        }
        if self.module.uses_bytes_builder {
            self.emit_bytes_builder_helpers();
        }

        // 4b''. Optional hash runtime helpers
        if self.module.uses_hash_i64 || self.module.uses_hash_str || self.module.uses_hash_bytes {
            self.emit_hash_i64_helper();
        }
        if self.module.uses_hash_str {
            self.emit_hash_str_helper();
        }
        if self.module.uses_hash_bytes {
            self.emit_hash_bytes_helper();
        }

        // 4c. Monomorphized array runtime helpers
        for helper in &self.module.array_helpers {
            self.emit_array_helper(*helper);
        }

        // 5. All monomorphized / lifted functions
        for func in &self.module.funcs {
            self.emit_func(func);
            self.out.push('\n');
        }

        // 6. WASI `_start` entrypoint
        writeln!(self.out, "  (func (export \"_start\")").unwrap();
        for (idx, bytes) in self.module.string_literals.iter().enumerate() {
            writeln!(
                self.out,
                "    (global.set $g_str_{idx} (array.new_data $str $str_lit_{idx} (i32.const 0) (i32.const {})))",
                bytes.len()
            )
            .unwrap();
        }
        writeln!(
            self.out,
            "    call {})",
            self.func_wat_name(self.module.main_func)
        )
        .unwrap();

        // 7. Passive data segments for interned string literals
        if !self.module.string_literals.is_empty() {
            self.out.push('\n');
            for (idx, bytes) in self.module.string_literals.iter().enumerate() {
                writeln!(
                    self.out,
                    "  (data $str_lit_{idx} \"{}\")",
                    format_wat_bytes(bytes)
                )
                .unwrap();
            }
        }

        self.out.push_str(")\n");
    }

    pub(super) fn func_wat_name(&self, id: FuncId) -> String {
        format!(
            "$f{}_{}",
            id.0,
            sanitize_wat_ident(&self.module.funcs[id.0].name)
        )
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
            if ty.is_gc_ref() {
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

    pub(super) fn indent(&mut self, n: usize) {
        for _ in 0..n {
            self.out.push(' ');
        }
    }
}
