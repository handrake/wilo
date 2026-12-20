use std::fmt::Write;

use crate::lower::{ArrayHelper, ArrayId, ArrayTarget, SigId};

use super::WatEmitter;
use super::types::{array_helper_name, format_local_type, format_val_type};

const WASI_PRELUDE_WAT: &str = include_str!("wat/wasi_prelude.wat");
const RUNTIME_SHIMS_WAT: &str = include_str!("wat/runtime_shims.wat");
const STRING_HELPERS_WAT: &str = include_str!("wat/string_helpers.wat");
const BYTES_HELPERS_WAT: &str = include_str!("wat/bytes_helpers.wat");
const BYTES_STR_HELPERS_WAT: &str = include_str!("wat/bytes_str_helpers.wat");
const BYTES_BUILDER_HELPERS_WAT: &str = include_str!("wat/bytes_builder_helpers.wat");

impl<'a> WatEmitter<'a> {
    pub(super) fn emit_wasi_prelude(&mut self) {
        // 2. WASI Preview 1 imports + exported scratch linear memory for I/O and clock
        self.out.push_str(WASI_PRELUDE_WAT);
        self.out.push('\n');
    }

    pub(super) fn emit_runtime_shims(&mut self) {
        // 4. Built-in runtime shims (`print-char`, `print-i64`, `clock-ns`)
        // Scratch linear memory layout (1 page):
        //   0..3   : iov.buf
        //   4..7   : iov.len
        //   8..11  : 4-byte UTF-8 scratch buffer for `$print_char`
        //   12..15 : nwritten out-param for `fd_write`
        //   16..23 : 8-byte aligned timestamp out-param for `$clock_ns`
        //   32..63 : decimal digit buffer for `$print_i64` (up to 20 bytes, written backwards from 64)
        self.out.push_str(RUNTIME_SHIMS_WAT);
        self.out.push('\n');
    }

    pub(super) fn emit_string_helpers(&mut self) {
        self.out.push_str(STRING_HELPERS_WAT);
        self.out.push('\n');
    }

    pub(super) fn emit_bytes_helpers(&mut self) {
        self.out.push_str(BYTES_HELPERS_WAT);
        self.out.push('\n');
    }

    pub(super) fn emit_bytes_str_helpers(&mut self) {
        self.out.push_str(BYTES_STR_HELPERS_WAT);
        self.out.push('\n');
    }

    pub(super) fn emit_bytes_builder_helpers(&mut self) {
        self.out.push_str(BYTES_BUILDER_HELPERS_WAT);
        self.out.push('\n');
    }

    pub(super) fn emit_hash_i64_helper(&mut self) {
        self.out.push_str(
            "  (func $hash_i64 (param $x i64) (result i64)\n\
             \x20   (local.set $x (i64.xor (local.get $x) (i64.shr_u (local.get $x) (i64.const 30))))\n\
             \x20   (local.set $x (i64.mul (local.get $x) (i64.const 0xbf58476d1ce4e5b9)))\n\
             \x20   (local.set $x (i64.xor (local.get $x) (i64.shr_u (local.get $x) (i64.const 27))))\n\
             \x20   (local.set $x (i64.mul (local.get $x) (i64.const 0x94d049bb133111eb)))\n\
             \x20   (i64.xor (local.get $x) (i64.shr_u (local.get $x) (i64.const 31))))\n\n",
        );
    }

    pub(super) fn emit_hash_str_helper(&mut self) {
        self.emit_hash_byte_array("$hash_str", "$str");
    }

    pub(super) fn emit_hash_bytes_helper(&mut self) {
        self.emit_hash_byte_array("$hash_bytes", "$bytes");
    }

    fn emit_hash_byte_array(&mut self, fname: &str, ty_name: &str) {
        writeln!(
            self.out,
            "  (func {fname} (param $s (ref {ty_name})) (result i64)\n\
             \x20   (local $h i64)\n\
             \x20   (local $i i32)\n\
             \x20   (local $len i32)\n\
             \x20   (local.set $h (i64.const 0xcbf29ce484222325))\n\
             \x20   (local.set $len (array.len (local.get $s)))\n\
             \x20   (block $done\n\
             \x20     (loop $loop\n\
             \x20       (br_if $done (i32.ge_u (local.get $i) (local.get $len)))\n\
             \x20       (local.set $h\n\
             \x20         (i64.mul\n\
             \x20           (i64.xor (local.get $h) (i64.extend_i32_u (array.get_u {ty_name} (local.get $s) (local.get $i))))\n\
             \x20           (i64.const 0x100000001b3)))\n\
             \x20       (local.set $i (i32.add (local.get $i) (i32.const 1)))\n\
             \x20       (br $loop)))\n\
             \x20   (return_call $hash_i64 (local.get $h)))\n"
        )
        .unwrap();
    }

    pub(super) fn emit_array_helper(&mut self, helper: ArrayHelper) {
        let fname = array_helper_name(helper);
        match helper {
            ArrayHelper::Make(target) => self.emit_array_make(&fname, target),
            ArrayHelper::Clone(target) => self.emit_array_clone(&fname, target),
            ArrayHelper::Init(target, sid) => self.emit_array_init(&fname, target, sid),
            ArrayHelper::Get(target) => self.emit_array_get(&fname, target),
            ArrayHelper::Set(target) => self.emit_array_set(&fname, target),
            ArrayHelper::SetInPlace(target) => self.emit_array_set_in_place(&fname, target),
            ArrayHelper::SwapInPlace(target) => self.emit_array_swap_in_place(&fname, target),
            ArrayHelper::Slice(target) => self.emit_array_slice(&fname, target),
            ArrayHelper::Concat(target) => self.emit_array_concat(&fname, target),
            ArrayHelper::Push(target) => self.emit_array_push(&fname, target),
            ArrayHelper::Insert(target) => self.emit_array_insert(&fname, target),
            ArrayHelper::Remove(target) => self.emit_array_remove(&fname, target),
        }
    }

    fn emit_trap_unless_valid_len(&mut self, var: &str) {
        writeln!(
            self.out,
            "    (if (i32.or (i64.lt_s (local.get {var}) (i64.const 0)) (i64.gt_s (local.get {var}) (i64.const 2147483647)))\n\
             \x20     (then (unreachable)))"
        )
        .unwrap();
    }

    fn emit_trap_if_len_overflow(&mut self, var: &str) {
        writeln!(
            self.out,
            "    (if (i64.gt_s (local.get {var}) (i64.const 2147483647))\n\
             \x20     (then (unreachable)))"
        )
        .unwrap();
    }

    fn emit_trap_unless_valid_index(&mut self, idx: &str, len_i32_expr: &str) {
        writeln!(
            self.out,
            "    (if (i32.or (i64.lt_s (local.get {idx}) (i64.const 0)) (i64.ge_s (local.get {idx}) (i64.extend_i32_u {len_i32_expr})))\n\
             \x20     (then (unreachable)))"
        )
        .unwrap();
    }

    fn emit_trap_unless_valid_slice(&mut self, start: &str, end: &str, len_i64: &str) {
        writeln!(
            self.out,
            "    (if (i32.or (i64.lt_s (local.get {start}) (i64.const 0)) (i32.or (i64.lt_s (local.get {end}) (local.get {start})) (i64.gt_s (local.get {end}) (local.get {len_i64}))))\n\
             \x20     (then (unreachable)))"
        )
        .unwrap();
    }

    fn emit_array_alloc(&mut self, id: usize, len_i32_expr: &str) {
        writeln!(
            self.out,
            "    (local.set $dst (array.new_default $arr_{id} {len_i32_expr}))"
        )
        .unwrap();
    }

    fn emit_array_copy(&mut self, id: usize, dst_off: &str, src: &str, src_off: &str, len: &str) {
        writeln!(
            self.out,
            "    (array.copy $arr_{id} $arr_{id} (ref.as_non_null (local.get $dst)) {dst_off} (local.get {src}) {src_off} {len})"
        )
        .unwrap();
    }

    fn emit_array_make(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                let elem_ty = format_val_type(self.module.arrays[id].elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $n i64) (param $val {elem_ty}) (result (ref {arr_ty}))"
                )
                .unwrap();
                self.emit_trap_unless_valid_len("$n");
                writeln!(
                    self.out,
                    "    (array.new {arr_ty} (local.get $val) (i32.wrap_i64 (local.get $n))))\n"
                )
                .unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $n i64) (result (ref {arr_ty}))"
                )
                .unwrap();
                self.emit_trap_unless_valid_len("$n");
                writeln!(
                    self.out,
                    "    (struct.new {arr_ty} (i32.wrap_i64 (local.get $n))))\n"
                )
                .unwrap();
            }
        }
    }

    fn emit_array_init(&mut self, fname: &str, target: ArrayTarget, SigId(sid): SigId) {
        let arr_ty = array_type_name(target);
        writeln!(
            self.out,
            "  (func {fname} (param $n i64) (param $f (ref $clo_{sid})) (result (ref {arr_ty}))\n\
             \x20   (local $len i32)\n\
             \x20   (local $i i32)"
        )
        .unwrap();
        if let ArrayTarget::Typed(ArrayId(id)) = target {
            writeln!(self.out, "    (local $dst (ref null $arr_{id}))").unwrap();
        }
        self.emit_trap_unless_valid_len("$n");
        writeln!(
            self.out,
            "    (local.set $len (i32.wrap_i64 (local.get $n)))"
        )
        .unwrap();
        if let ArrayTarget::Typed(ArrayId(id)) = target {
            self.emit_array_alloc(id, "(local.get $len)");
        }
        let call_f = format!(
            "(call_ref $fn_{sid}\n\
             \x20         (local.get $f)\n\
             \x20         (i64.extend_i32_u (local.get $i))\n\
             \x20         (struct.get $clo_{sid} $code (local.get $f)))"
        );
        writeln!(
            self.out,
            "    (block $done\n\
             \x20     (loop $fill\n\
             \x20       (br_if $done (i32.ge_u (local.get $i) (local.get $len)))"
        )
        .unwrap();
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                writeln!(
                    self.out,
                    "        (array.set $arr_{id}\n\
                     \x20         (ref.as_non_null (local.get $dst))\n\
                     \x20         (local.get $i)\n\
                     \x20         {call_f})"
                )
                .unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(self.out, "        {call_f}").unwrap();
            }
        }
        writeln!(
            self.out,
            "        (local.set $i (i32.add (local.get $i) (i32.const 1)))\n\
             \x20       (br $fill)))"
        )
        .unwrap();
        match target {
            ArrayTarget::Typed(_) => {
                writeln!(self.out, "    (ref.as_non_null (local.get $dst)))\n").unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(self.out, "    (struct.new $arr_unit (local.get $len)))\n").unwrap();
            }
        }
    }

    fn emit_array_get(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_expr = array_len_expr(target, "$a");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                let elem_wasm = self.module.arrays[id].elem_wasm;
                let elem_ty = format_val_type(elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64) (result {elem_ty})"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$idx", &len_expr);
                let get_expr =
                    format!("(array.get {arr_ty} (local.get $a) (i32.wrap_i64 (local.get $idx)))");
                if elem_wasm.is_gc_ref() {
                    writeln!(self.out, "    (ref.as_non_null {get_expr}))\n").unwrap();
                } else {
                    writeln!(self.out, "    {get_expr})\n").unwrap();
                }
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64)"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$idx", &len_expr);
                writeln!(self.out, "  )\n").unwrap();
            }
        }
    }

    fn emit_array_set(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_expr = array_len_expr(target, "$a");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                let elem_ty = format_val_type(self.module.arrays[id].elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64) (param $val {elem_ty}) (result (ref {arr_ty}))\n\
                     \x20   (local $len i32)\n\
                     \x20   (local $dst (ref null {arr_ty}))\n\
                     \x20   (local.set $len {len_expr})"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$idx", "(local.get $len)");
                self.emit_array_alloc(id, "(local.get $len)");
                self.emit_array_copy(
                    id,
                    "(i32.const 0)",
                    "$a",
                    "(i32.const 0)",
                    "(local.get $len)",
                );
                writeln!(
                    self.out,
                    "    (array.set {arr_ty} (ref.as_non_null (local.get $dst)) (i32.wrap_i64 (local.get $idx)) (local.get $val))\n\
                     \x20   (ref.as_non_null (local.get $dst)))\n"
                )
                .unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64) (result (ref {arr_ty}))\n\
                     \x20   (local $len i32)\n\
                     \x20   (local.set $len {len_expr})"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$idx", "(local.get $len)");
                writeln!(self.out, "    (struct.new {arr_ty} (local.get $len)))\n").unwrap();
            }
        }
    }

    fn emit_array_slice(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_expr = array_len_expr(target, "$a");
        writeln!(
            self.out,
            "  (func {fname} (param $a (ref {arr_ty})) (param $start i64) (param $end i64) (result (ref {arr_ty}))\n\
             \x20   (local $len i64)"
        )
        .unwrap();
        if let ArrayTarget::Typed(ArrayId(id)) = target {
            writeln!(
                self.out,
                "    (local $n i32)\n\
                 \x20   (local $dst (ref null $arr_{id}))"
            )
            .unwrap();
        }
        writeln!(
            self.out,
            "    (local.set $len (i64.extend_i32_u {len_expr}))"
        )
        .unwrap();
        self.emit_trap_unless_valid_slice("$start", "$end", "$len");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                writeln!(
                    self.out,
                    "    (local.set $n (i32.wrap_i64 (i64.sub (local.get $end) (local.get $start))))"
                )
                .unwrap();
                self.emit_array_alloc(id, "(local.get $n)");
                self.emit_array_copy(
                    id,
                    "(i32.const 0)",
                    "$a",
                    "(i32.wrap_i64 (local.get $start))",
                    "(local.get $n)",
                );
                writeln!(self.out, "    (ref.as_non_null (local.get $dst)))\n").unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "    (struct.new $arr_unit (i32.wrap_i64 (i64.sub (local.get $end) (local.get $start)))))\n"
                )
                .unwrap();
            }
        }
    }

    fn emit_array_concat(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_a = array_len_expr(target, "$a");
        let len_b = array_len_expr(target, "$b");
        writeln!(
            self.out,
            "  (func {fname} (param $a (ref {arr_ty})) (param $b (ref {arr_ty})) (result (ref {arr_ty}))\n\
             \x20   (local $la i32)\n\
             \x20   (local $lb i32)\n\
             \x20   (local $total i64)"
        )
        .unwrap();
        if let ArrayTarget::Typed(ArrayId(id)) = target {
            writeln!(self.out, "    (local $dst (ref null $arr_{id}))").unwrap();
        }
        writeln!(
            self.out,
            "    (local.set $la {len_a})\n\
             \x20   (local.set $lb {len_b})\n\
             \x20   (local.set $total (i64.add (i64.extend_i32_u (local.get $la)) (i64.extend_i32_u (local.get $lb))))"
        )
        .unwrap();
        self.emit_trap_if_len_overflow("$total");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                self.emit_array_alloc(id, "(i32.wrap_i64 (local.get $total))");
                self.emit_array_copy(
                    id,
                    "(i32.const 0)",
                    "$a",
                    "(i32.const 0)",
                    "(local.get $la)",
                );
                self.emit_array_copy(
                    id,
                    "(local.get $la)",
                    "$b",
                    "(i32.const 0)",
                    "(local.get $lb)",
                );
                writeln!(self.out, "    (ref.as_non_null (local.get $dst)))\n").unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "    (struct.new $arr_unit (i32.wrap_i64 (local.get $total))))\n"
                )
                .unwrap();
            }
        }
    }

    fn emit_array_push(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_a = array_len_expr(target, "$a");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                let elem_ty = format_val_type(self.module.arrays[id].elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $val {elem_ty}) (result (ref {arr_ty}))\n\
                     \x20   (local $la i32)\n\
                     \x20   (local $total i64)\n\
                     \x20   (local $dst (ref null {arr_ty}))\n\
                     \x20   (local.set $la {len_a})\n\
                     \x20   (local.set $total (i64.add (i64.extend_i32_u (local.get $la)) (i64.const 1)))"
                )
                .unwrap();
                self.emit_trap_if_len_overflow("$total");
                self.emit_array_alloc(id, "(i32.wrap_i64 (local.get $total))");
                self.emit_array_copy(
                    id,
                    "(i32.const 0)",
                    "$a",
                    "(i32.const 0)",
                    "(local.get $la)",
                );
                writeln!(
                    self.out,
                    "    (array.set {arr_ty} (ref.as_non_null (local.get $dst)) (local.get $la) (local.get $val))\n\
                     \x20   (ref.as_non_null (local.get $dst)))\n"
                )
                .unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (result (ref {arr_ty}))\n\
                     \x20   (local $total i64)\n\
                     \x20   (local.set $total (i64.add (i64.extend_i32_u {len_a}) (i64.const 1)))"
                )
                .unwrap();
                self.emit_trap_if_len_overflow("$total");
                writeln!(
                    self.out,
                    "    (struct.new {arr_ty} (i32.wrap_i64 (local.get $total))))\n"
                )
                .unwrap();
            }
        }
    }

    fn emit_trap_unless_valid_insert_index(&mut self, idx: &str, len_i64: &str) {
        writeln!(
            self.out,
            "    (if (i32.or (i64.lt_s (local.get {idx}) (i64.const 0)) (i64.gt_s (local.get {idx}) (local.get {len_i64})))\n\
             \x20     (then (unreachable)))"
        )
        .unwrap();
    }

    fn emit_array_insert(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_a = array_len_expr(target, "$a");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                let elem_ty = format_val_type(self.module.arrays[id].elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64) (param $val {elem_ty}) (result (ref {arr_ty}))\n\
                     \x20   (local $la i32)\n\
                     \x20   (local $len64 i64)\n\
                     \x20   (local $total i64)\n\
                     \x20   (local $i i32)\n\
                     \x20   (local $dst (ref null {arr_ty}))\n\
                     \x20   (local.set $la {len_a})\n\
                     \x20   (local.set $len64 (i64.extend_i32_u (local.get $la)))"
                )
                .unwrap();
                self.emit_trap_unless_valid_insert_index("$idx", "$len64");
                writeln!(
                    self.out,
                    "    (local.set $total (i64.add (local.get $len64) (i64.const 1)))"
                )
                .unwrap();
                self.emit_trap_if_len_overflow("$total");
                writeln!(
                    self.out,
                    "    (local.set $i (i32.wrap_i64 (local.get $idx)))"
                )
                .unwrap();
                self.emit_array_alloc(id, "(i32.wrap_i64 (local.get $total))");
                self.emit_array_copy(id, "(i32.const 0)", "$a", "(i32.const 0)", "(local.get $i)");
                writeln!(
                    self.out,
                    "    (array.set {arr_ty} (ref.as_non_null (local.get $dst)) (local.get $i) (local.get $val))"
                )
                .unwrap();
                self.emit_array_copy(
                    id,
                    "(i32.add (local.get $i) (i32.const 1))",
                    "$a",
                    "(local.get $i)",
                    "(i32.sub (local.get $la) (local.get $i))",
                );
                writeln!(self.out, "    (ref.as_non_null (local.get $dst)))\n").unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64) (result (ref {arr_ty}))\n\
                     \x20   (local $len64 i64)\n\
                     \x20   (local $total i64)\n\
                     \x20   (local.set $len64 (i64.extend_i32_u {len_a}))"
                )
                .unwrap();
                self.emit_trap_unless_valid_insert_index("$idx", "$len64");
                writeln!(
                    self.out,
                    "    (local.set $total (i64.add (local.get $len64) (i64.const 1)))"
                )
                .unwrap();
                self.emit_trap_if_len_overflow("$total");
                writeln!(
                    self.out,
                    "    (struct.new {arr_ty} (i32.wrap_i64 (local.get $total))))\n"
                )
                .unwrap();
            }
        }
    }

    fn emit_array_remove(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_a = array_len_expr(target, "$a");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64) (result (ref {arr_ty}))\n\
                     \x20   (local $la i32)\n\
                     \x20   (local $new_len i32)\n\
                     \x20   (local $i i32)\n\
                     \x20   (local $dst (ref null {arr_ty}))\n\
                     \x20   (local.set $la {len_a})"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$idx", "(local.get $la)");
                writeln!(
                    self.out,
                    "    (local.set $i (i32.wrap_i64 (local.get $idx)))\n\
                     \x20   (local.set $new_len (i32.sub (local.get $la) (i32.const 1)))"
                )
                .unwrap();
                self.emit_array_alloc(id, "(local.get $new_len)");
                self.emit_array_copy(id, "(i32.const 0)", "$a", "(i32.const 0)", "(local.get $i)");
                self.emit_array_copy(
                    id,
                    "(local.get $i)",
                    "$a",
                    "(i32.add (local.get $i) (i32.const 1))",
                    "(i32.sub (local.get $new_len) (local.get $i))",
                );
                writeln!(self.out, "    (ref.as_non_null (local.get $dst)))\n").unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64) (result (ref {arr_ty}))\n\
                     \x20   (local $la i32)\n\
                     \x20   (local.set $la {len_a})"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$idx", "(local.get $la)");
                writeln!(
                    self.out,
                    "    (struct.new {arr_ty} (i32.sub (local.get $la) (i32.const 1))))\n"
                )
                .unwrap();
            }
        }
    }

    fn emit_array_clone(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_expr = array_len_expr(target, "$a");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (result (ref {arr_ty}))\n\
                     \x20   (local $len i32)\n\
                     \x20   (local $dst (ref null {arr_ty}))\n\
                     \x20   (local.set $len {len_expr})"
                )
                .unwrap();
                self.emit_array_alloc(id, "(local.get $len)");
                self.emit_array_copy(
                    id,
                    "(i32.const 0)",
                    "$a",
                    "(i32.const 0)",
                    "(local.get $len)",
                );
                writeln!(self.out, "    (ref.as_non_null (local.get $dst)))\n").unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (result (ref {arr_ty}))\n\
                     \x20   (struct.new {arr_ty} {len_expr}))\n"
                )
                .unwrap();
            }
        }
    }

    fn emit_array_set_in_place(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_expr = array_len_expr(target, "$a");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                let elem_ty = format_val_type(self.module.arrays[id].elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64) (param $val {elem_ty}) (result (ref {arr_ty}))"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$idx", &len_expr);
                writeln!(
                    self.out,
                    "    (array.set {arr_ty} (local.get $a) (i32.wrap_i64 (local.get $idx)) (local.get $val))\n\
                     \x20   (local.get $a))\n"
                )
                .unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $idx i64) (result (ref {arr_ty}))"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$idx", &len_expr);
                writeln!(self.out, "    (local.get $a))\n").unwrap();
            }
        }
    }

    fn emit_array_swap_in_place(&mut self, fname: &str, target: ArrayTarget) {
        let arr_ty = array_type_name(target);
        let len_expr = array_len_expr(target, "$a");
        match target {
            ArrayTarget::Typed(ArrayId(id)) => {
                let elem_local = format_local_type(self.module.arrays[id].elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $i i64) (param $j i64) (result (ref {arr_ty}))\n\
                     \x20   (local $len i32)\n\
                     \x20   (local $ii i32)\n\
                     \x20   (local $jj i32)\n\
                     \x20   (local $tmp {elem_local})\n\
                     \x20   (local.set $len {len_expr})"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$i", "(local.get $len)");
                self.emit_trap_unless_valid_index("$j", "(local.get $len)");
                writeln!(
                    self.out,
                    "    (local.set $ii (i32.wrap_i64 (local.get $i)))\n\
                     \x20   (local.set $jj (i32.wrap_i64 (local.get $j)))\n\
                     \x20   (local.set $tmp (array.get {arr_ty} (local.get $a) (local.get $ii)))\n\
                     \x20   (array.set {arr_ty} (local.get $a) (local.get $ii) (array.get {arr_ty} (local.get $a) (local.get $jj)))\n\
                     \x20   (array.set {arr_ty} (local.get $a) (local.get $jj) (local.get $tmp))\n\
                     \x20   (local.get $a))\n"
                )
                .unwrap();
            }
            ArrayTarget::Unit => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref {arr_ty})) (param $i i64) (param $j i64) (result (ref {arr_ty}))\n\
                     \x20   (local $len i32)\n\
                     \x20   (local.set $len {len_expr})"
                )
                .unwrap();
                self.emit_trap_unless_valid_index("$i", "(local.get $len)");
                self.emit_trap_unless_valid_index("$j", "(local.get $len)");
                writeln!(self.out, "    (local.get $a))\n").unwrap();
            }
        }
    }
}

fn array_type_name(target: ArrayTarget) -> String {
    match target {
        ArrayTarget::Typed(ArrayId(id)) => format!("$arr_{id}"),
        ArrayTarget::Unit => "$arr_unit".into(),
    }
}

fn array_len_expr(target: ArrayTarget, var: &str) -> String {
    match target {
        ArrayTarget::Typed(_) => format!("(array.len (local.get {var}))"),
        ArrayTarget::Unit => format!("(struct.get $arr_unit $len (local.get {var}))"),
    }
}
