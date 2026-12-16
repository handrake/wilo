use std::fmt::Write;

use crate::lower::{ArrayHelper, ArrayId, ArrayTarget, SigId};

use super::WatEmitter;
use super::types::{array_helper_name, format_val_type};

impl<'a> WatEmitter<'a> {
    pub(super) fn emit_wasi_prelude(&mut self) {
        // 2. WASI Preview 1 imports + exported scratch linear memory for I/O and clock
        self.out.push_str(
            "  (import \"wasi_snapshot_preview1\" \"fd_write\"\n\
             \x20   (func $fd_write (param i32 i32 i32 i32) (result i32)))\n\
             \x20 (import \"wasi_snapshot_preview1\" \"clock_time_get\"\n\
             \x20   (func $clock_time_get (param i32 i64 i32) (result i32)))\n\
             \x20 (memory (export \"memory\") 1)\n\n",
        );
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
        self.out.push_str(
            "  (func $print_char (param $c i32)\n\
             \x20   (local $len i32)\n\
             \x20   (if (i32.lt_u (local.get $c) (i32.const 128))\n\
             \x20     (then\n\
             \x20       (i32.store8 (i32.const 8) (local.get $c))\n\
             \x20       (local.set $len (i32.const 1)))\n\
             \x20     (else\n\
             \x20       (if (i32.lt_u (local.get $c) (i32.const 2048))\n\
             \x20         (then\n\
             \x20           (i32.store8 (i32.const 8) (i32.or (i32.const 192) (i32.shr_u (local.get $c) (i32.const 6))))\n\
             \x20           (i32.store8 (i32.const 9) (i32.or (i32.const 128) (i32.and (local.get $c) (i32.const 63))))\n\
             \x20           (local.set $len (i32.const 2)))\n\
             \x20         (else\n\
             \x20           (if (i32.lt_u (local.get $c) (i32.const 65536))\n\
             \x20             (then\n\
             \x20               (i32.store8 (i32.const 8) (i32.or (i32.const 224) (i32.shr_u (local.get $c) (i32.const 12))))\n\
             \x20               (i32.store8 (i32.const 9) (i32.or (i32.const 128) (i32.and (i32.shr_u (local.get $c) (i32.const 6)) (i32.const 63))))\n\
             \x20               (i32.store8 (i32.const 10) (i32.or (i32.const 128) (i32.and (local.get $c) (i32.const 63))))\n\
             \x20               (local.set $len (i32.const 3)))\n\
             \x20             (else\n\
             \x20               (i32.store8 (i32.const 8) (i32.or (i32.const 240) (i32.shr_u (local.get $c) (i32.const 18))))\n\
             \x20               (i32.store8 (i32.const 9) (i32.or (i32.const 128) (i32.and (i32.shr_u (local.get $c) (i32.const 12)) (i32.const 63))))\n\
             \x20               (i32.store8 (i32.const 10) (i32.or (i32.const 128) (i32.and (i32.shr_u (local.get $c) (i32.const 6)) (i32.const 63))))\n\
             \x20               (i32.store8 (i32.const 11) (i32.or (i32.const 128) (i32.and (local.get $c) (i32.const 63))))\n\
             \x20               (local.set $len (i32.const 4))))))))\n\
             \x20   (i32.store (i32.const 0) (i32.const 8))\n\
             \x20   (i32.store (i32.const 4) (local.get $len))\n\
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
    }

    pub(super) fn emit_string_helpers(&mut self) {
        self.out.push_str(
            "  (func $str_eq (param $a (ref $str)) (param $b (ref $str)) (result i32)\n\
             \x20   (local $len i32)\n\
             \x20   (local $i i32)\n\
             \x20   (if (ref.eq (local.get $a) (local.get $b))\n\
             \x20     (then (return (i32.const 1))))\n\
             \x20   (local.set $len (array.len (local.get $a)))\n\
             \x20   (if (i32.ne (local.get $len) (array.len (local.get $b)))\n\
             \x20     (then (return (i32.const 0))))\n\
             \x20   (block $done\n\
             \x20     (loop $cmp\n\
             \x20       (br_if $done (i32.ge_u (local.get $i) (local.get $len)))\n\
             \x20       (if (i32.ne\n\
             \x20             (array.get_u $str (local.get $a) (local.get $i))\n\
             \x20             (array.get_u $str (local.get $b) (local.get $i)))\n\
             \x20         (then (return (i32.const 0))))\n\
             \x20       (local.set $i (i32.add (local.get $i) (i32.const 1)))\n\
             \x20       (br $cmp)))\n\
             \x20   (i32.const 1))\n\n\
             \x20 (func $str_cmp (param $a (ref $str)) (param $b (ref $str)) (result i32)\n\
             \x20   (local $la i32)\n\
             \x20   (local $lb i32)\n\
             \x20   (local $min i32)\n\
             \x20   (local $i i32)\n\
             \x20   (local $ca i32)\n\
             \x20   (local $cb i32)\n\
             \x20   (if (ref.eq (local.get $a) (local.get $b))\n\
             \x20     (then (return (i32.const 0))))\n\
             \x20   (local.set $la (array.len (local.get $a)))\n\
             \x20   (local.set $lb (array.len (local.get $b)))\n\
             \x20   (local.set $min (select (local.get $la) (local.get $lb) (i32.lt_u (local.get $la) (local.get $lb))))\n\
             \x20   (block $done\n\
             \x20     (loop $cmp\n\
             \x20       (br_if $done (i32.ge_u (local.get $i) (local.get $min)))\n\
             \x20       (local.set $ca (array.get_u $str (local.get $a) (local.get $i)))\n\
             \x20       (local.set $cb (array.get_u $str (local.get $b) (local.get $i)))\n\
             \x20       (if (i32.lt_u (local.get $ca) (local.get $cb))\n\
             \x20         (then (return (i32.const -1))))\n\
             \x20       (if (i32.gt_u (local.get $ca) (local.get $cb))\n\
             \x20         (then (return (i32.const 1))))\n\
             \x20       (local.set $i (i32.add (local.get $i) (i32.const 1)))\n\
             \x20       (br $cmp)))\n\
             \x20   (if (i32.lt_u (local.get $la) (local.get $lb))\n\
             \x20     (then (return (i32.const -1))))\n\
             \x20   (if (i32.gt_u (local.get $la) (local.get $lb))\n\
             \x20     (then (return (i32.const 1))))\n\
             \x20   (i32.const 0))\n\n\
             \x20 (func $str_byte_at (param $s (ref $str)) (param $idx i64) (result i32)\n\
             \x20   (if (i32.or\n\
             \x20         (i64.lt_s (local.get $idx) (i64.const 0))\n\
             \x20         (i64.ge_s (local.get $idx) (i64.extend_i32_u (array.len (local.get $s)))))\n\
             \x20     (then (unreachable)))\n\
             \x20   (array.get_u $str (local.get $s) (i32.wrap_i64 (local.get $idx))))\n\n\
             \x20 (func $str_concat (param $a (ref $str)) (param $b (ref $str)) (result (ref $str))\n\
             \x20   (local $la i32)\n\
             \x20   (local $lb i32)\n\
             \x20   (local $total i64)\n\
             \x20   (local $dst (ref null $str))\n\
             \x20   (local.set $la (array.len (local.get $a)))\n\
             \x20   (local.set $lb (array.len (local.get $b)))\n\
             \x20   (local.set $total (i64.add (i64.extend_i32_u (local.get $la)) (i64.extend_i32_u (local.get $lb))))\n\
             \x20   (if (i64.gt_s (local.get $total) (i64.const 2147483647))\n\
             \x20     (then (unreachable)))\n\
             \x20   (local.set $dst (array.new_default $str (i32.wrap_i64 (local.get $total))))\n\
             \x20   (array.copy $str $str (ref.as_non_null (local.get $dst)) (i32.const 0) (local.get $a) (i32.const 0) (local.get $la))\n\
             \x20   (array.copy $str $str (ref.as_non_null (local.get $dst)) (local.get $la) (local.get $b) (i32.const 0) (local.get $lb))\n\
             \x20   (ref.as_non_null (local.get $dst)))\n\n\
             \x20 (func $str_slice (param $s (ref $str)) (param $start i64) (param $end i64) (result (ref $str))\n\
             \x20   (local $len i64)\n\
             \x20   (local $n i32)\n\
             \x20   (local $dst (ref null $str))\n\
             \x20   (local.set $len (i64.extend_i32_u (array.len (local.get $s))))\n\
             \x20   (if (i32.or\n\
             \x20         (i64.lt_s (local.get $start) (i64.const 0))\n\
             \x20         (i32.or\n\
             \x20           (i64.lt_s (local.get $end) (local.get $start))\n\
             \x20           (i64.gt_s (local.get $end) (local.get $len))))\n\
             \x20     (then (unreachable)))\n\
             \x20   (local.set $n (i32.wrap_i64 (i64.sub (local.get $end) (local.get $start))))\n\
             \x20   (local.set $dst (array.new_default $str (local.get $n)))\n\
             \x20   (array.copy $str $str (ref.as_non_null (local.get $dst)) (i32.const 0) (local.get $s) (i32.wrap_i64 (local.get $start)) (local.get $n))\n\
             \x20   (ref.as_non_null (local.get $dst)))\n\n\
             \x20 (func $print_str (param $s (ref $str))\n\
             \x20   (local $len i32)\n\
             \x20   (local $off i32)\n\
             \x20   (local $chunk i32)\n\
             \x20   (local $i i32)\n\
             \x20   (local.set $len (array.len (local.get $s)))\n\
             \x20   (block $done\n\
             \x20     (loop $chunks\n\
             \x20       (br_if $done (i32.ge_u (local.get $off) (local.get $len)))\n\
             \x20       (local.set $chunk (i32.sub (local.get $len) (local.get $off)))\n\
             \x20       (if (i32.gt_u (local.get $chunk) (i32.const 65472))\n\
             \x20         (then (local.set $chunk (i32.const 65472))))\n\
             \x20       (local.set $i (i32.const 0))\n\
             \x20       (block $copy_done\n\
             \x20         (loop $copy\n\
             \x20           (br_if $copy_done (i32.ge_u (local.get $i) (local.get $chunk)))\n\
             \x20           (i32.store8\n\
             \x20             (i32.add (i32.const 64) (local.get $i))\n\
             \x20             (array.get_u $str (local.get $s) (i32.add (local.get $off) (local.get $i))))\n\
             \x20           (local.set $i (i32.add (local.get $i) (i32.const 1)))\n\
             \x20           (br $copy)))\n\
             \x20       (i32.store (i32.const 0) (i32.const 64))\n\
             \x20       (i32.store (i32.const 4) (local.get $chunk))\n\
             \x20       (drop (call $fd_write\n\
             \x20         (i32.const 1)\n\
             \x20         (i32.const 0)\n\
             \x20         (i32.const 1)\n\
             \x20         (i32.const 12)))\n\
             \x20       (local.set $off (i32.add (local.get $off) (local.get $chunk)))\n\
             \x20       (br $chunks))))\n\n\
             \x20 (func $println (param $s (ref $str))\n\
             \x20   (call $print_str (local.get $s))\n\
             \x20   (return_call $print_char (i32.const 10)))\n\n",
        );
    }

    pub(super) fn emit_array_helper(&mut self, helper: ArrayHelper) {
        let fname = array_helper_name(helper);
        match helper {
            ArrayHelper::Make(target) => self.emit_array_make(&fname, target),
            ArrayHelper::Init(target, sid) => self.emit_array_init(&fname, target, sid),
            ArrayHelper::Get(target) => self.emit_array_get(&fname, target),
            ArrayHelper::Set(target) => self.emit_array_set(&fname, target),
            ArrayHelper::Slice(target) => self.emit_array_slice(&fname, target),
            ArrayHelper::Concat(target) => self.emit_array_concat(&fname, target),
            ArrayHelper::Push(target) => self.emit_array_push(&fname, target),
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
