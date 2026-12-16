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
            ArrayHelper::Make(ArrayTarget::Typed(ArrayId(id))) => {
                let elem_ty = format_val_type(self.module.arrays[id].elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $n i64) (param $val {elem_ty}) (result (ref $arr_{id}))\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $n) (i64.const 0)) (i64.gt_s (local.get $n) (i64.const 2147483647)))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (array.new $arr_{id} (local.get $val) (i32.wrap_i64 (local.get $n))))\n"
                )
                .unwrap();
            }
            ArrayHelper::Make(ArrayTarget::Unit) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $n i64) (result (ref $arr_unit))\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $n) (i64.const 0)) (i64.gt_s (local.get $n) (i64.const 2147483647)))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (struct.new $arr_unit (i32.wrap_i64 (local.get $n))))\n"
                )
                .unwrap();
            }
            ArrayHelper::Init(ArrayTarget::Typed(ArrayId(id)), SigId(sid)) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $n i64) (param $f (ref $clo_{sid})) (result (ref $arr_{id}))\n\
                     \x20   (local $len i32)\n\
                     \x20   (local $i i32)\n\
                     \x20   (local $dst (ref null $arr_{id}))\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $n) (i64.const 0)) (i64.gt_s (local.get $n) (i64.const 2147483647)))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (local.set $len (i32.wrap_i64 (local.get $n)))\n\
                     \x20   (local.set $dst (array.new_default $arr_{id} (local.get $len)))\n\
                     \x20   (block $done\n\
                     \x20     (loop $fill\n\
                     \x20       (br_if $done (i32.ge_u (local.get $i) (local.get $len)))\n\
                     \x20       (array.set $arr_{id}\n\
                     \x20         (ref.as_non_null (local.get $dst))\n\
                     \x20         (local.get $i)\n\
                     \x20         (call_ref $fn_{sid}\n\
                     \x20           (local.get $f)\n\
                     \x20           (i64.extend_i32_u (local.get $i))\n\
                     \x20           (struct.get $clo_{sid} $code (local.get $f))))\n\
                     \x20       (local.set $i (i32.add (local.get $i) (i32.const 1)))\n\
                     \x20       (br $fill)))\n\
                     \x20   (ref.as_non_null (local.get $dst)))\n"
                )
                .unwrap();
            }
            ArrayHelper::Init(ArrayTarget::Unit, SigId(sid)) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $n i64) (param $f (ref $clo_{sid})) (result (ref $arr_unit))\n\
                     \x20   (local $len i32)\n\
                     \x20   (local $i i32)\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $n) (i64.const 0)) (i64.gt_s (local.get $n) (i64.const 2147483647)))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (local.set $len (i32.wrap_i64 (local.get $n)))\n\
                     \x20   (block $done\n\
                     \x20     (loop $fill\n\
                     \x20       (br_if $done (i32.ge_u (local.get $i) (local.get $len)))\n\
                     \x20       (call_ref $fn_{sid}\n\
                     \x20         (local.get $f)\n\
                     \x20         (i64.extend_i32_u (local.get $i))\n\
                     \x20         (struct.get $clo_{sid} $code (local.get $f)))\n\
                     \x20       (local.set $i (i32.add (local.get $i) (i32.const 1)))\n\
                     \x20       (br $fill)))\n\
                     \x20   (struct.new $arr_unit (local.get $len)))\n"
                )
                .unwrap();
            }
            ArrayHelper::Get(ArrayTarget::Typed(ArrayId(id))) => {
                let elem_wasm = self.module.arrays[id].elem_wasm;
                let elem_ty = format_val_type(elem_wasm);
                let read_expr = if elem_wasm.is_gc_ref() {
                    format!(
                        "(ref.as_non_null (array.get $arr_{id} (local.get $a) (i32.wrap_i64 (local.get $idx))))"
                    )
                } else {
                    format!("(array.get $arr_{id} (local.get $a) (i32.wrap_i64 (local.get $idx)))")
                };
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_{id})) (param $idx i64) (result {elem_ty})\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $idx) (i64.const 0)) (i64.ge_s (local.get $idx) (i64.extend_i32_u (array.len (local.get $a)))))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   {read_expr})\n"
                )
                .unwrap();
            }
            ArrayHelper::Get(ArrayTarget::Unit) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_unit)) (param $idx i64)\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $idx) (i64.const 0)) (i64.ge_s (local.get $idx) (i64.extend_i32_u (struct.get $arr_unit $len (local.get $a)))))\n\
                     \x20     (then (unreachable))))\n"
                )
                .unwrap();
            }
            ArrayHelper::Set(ArrayTarget::Typed(ArrayId(id))) => {
                let elem_ty = format_val_type(self.module.arrays[id].elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_{id})) (param $idx i64) (param $val {elem_ty}) (result (ref $arr_{id}))\n\
                     \x20   (local $len i32)\n\
                     \x20   (local $dst (ref null $arr_{id}))\n\
                     \x20   (local.set $len (array.len (local.get $a)))\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $idx) (i64.const 0)) (i64.ge_s (local.get $idx) (i64.extend_i32_u (local.get $len))))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (local.set $dst (array.new_default $arr_{id} (local.get $len)))\n\
                     \x20   (array.copy $arr_{id} $arr_{id} (ref.as_non_null (local.get $dst)) (i32.const 0) (local.get $a) (i32.const 0) (local.get $len))\n\
                     \x20   (array.set $arr_{id} (ref.as_non_null (local.get $dst)) (i32.wrap_i64 (local.get $idx)) (local.get $val))\n\
                     \x20   (ref.as_non_null (local.get $dst)))\n"
                )
                .unwrap();
            }
            ArrayHelper::Set(ArrayTarget::Unit) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_unit)) (param $idx i64) (result (ref $arr_unit))\n\
                     \x20   (local $len i32)\n\
                     \x20   (local.set $len (struct.get $arr_unit $len (local.get $a)))\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $idx) (i64.const 0)) (i64.ge_s (local.get $idx) (i64.extend_i32_u (local.get $len))))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (struct.new $arr_unit (local.get $len)))\n"
                )
                .unwrap();
            }
            ArrayHelper::Slice(ArrayTarget::Typed(ArrayId(id))) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_{id})) (param $start i64) (param $end i64) (result (ref $arr_{id}))\n\
                     \x20   (local $len i64)\n\
                     \x20   (local $n i32)\n\
                     \x20   (local $dst (ref null $arr_{id}))\n\
                     \x20   (local.set $len (i64.extend_i32_u (array.len (local.get $a))))\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $start) (i64.const 0)) (i32.or (i64.lt_s (local.get $end) (local.get $start)) (i64.gt_s (local.get $end) (local.get $len))))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (local.set $n (i32.wrap_i64 (i64.sub (local.get $end) (local.get $start))))\n\
                     \x20   (local.set $dst (array.new_default $arr_{id} (local.get $n)))\n\
                     \x20   (array.copy $arr_{id} $arr_{id} (ref.as_non_null (local.get $dst)) (i32.const 0) (local.get $a) (i32.wrap_i64 (local.get $start)) (local.get $n))\n\
                     \x20   (ref.as_non_null (local.get $dst)))\n"
                )
                .unwrap();
            }
            ArrayHelper::Slice(ArrayTarget::Unit) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_unit)) (param $start i64) (param $end i64) (result (ref $arr_unit))\n\
                     \x20   (local $len i64)\n\
                     \x20   (local.set $len (i64.extend_i32_u (struct.get $arr_unit $len (local.get $a))))\n\
                     \x20   (if (i32.or (i64.lt_s (local.get $start) (i64.const 0)) (i32.or (i64.lt_s (local.get $end) (local.get $start)) (i64.gt_s (local.get $end) (local.get $len))))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (struct.new $arr_unit (i32.wrap_i64 (i64.sub (local.get $end) (local.get $start)))))\n"
                )
                .unwrap();
            }
            ArrayHelper::Concat(ArrayTarget::Typed(ArrayId(id))) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_{id})) (param $b (ref $arr_{id})) (result (ref $arr_{id}))\n\
                     \x20   (local $la i32)\n\
                     \x20   (local $lb i32)\n\
                     \x20   (local $total i64)\n\
                     \x20   (local $dst (ref null $arr_{id}))\n\
                     \x20   (local.set $la (array.len (local.get $a)))\n\
                     \x20   (local.set $lb (array.len (local.get $b)))\n\
                     \x20   (local.set $total (i64.add (i64.extend_i32_u (local.get $la)) (i64.extend_i32_u (local.get $lb))))\n\
                     \x20   (if (i64.gt_s (local.get $total) (i64.const 2147483647))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (local.set $dst (array.new_default $arr_{id} (i32.wrap_i64 (local.get $total))))\n\
                     \x20   (array.copy $arr_{id} $arr_{id} (ref.as_non_null (local.get $dst)) (i32.const 0) (local.get $a) (i32.const 0) (local.get $la))\n\
                     \x20   (array.copy $arr_{id} $arr_{id} (ref.as_non_null (local.get $dst)) (local.get $la) (local.get $b) (i32.const 0) (local.get $lb))\n\
                     \x20   (ref.as_non_null (local.get $dst)))\n"
                )
                .unwrap();
            }
            ArrayHelper::Concat(ArrayTarget::Unit) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_unit)) (param $b (ref $arr_unit)) (result (ref $arr_unit))\n\
                     \x20   (local $total i64)\n\
                     \x20   (local.set $total (i64.add (i64.extend_i32_u (struct.get $arr_unit $len (local.get $a))) (i64.extend_i32_u (struct.get $arr_unit $len (local.get $b)))))\n\
                     \x20   (if (i64.gt_s (local.get $total) (i64.const 2147483647))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (struct.new $arr_unit (i32.wrap_i64 (local.get $total))))\n"
                )
                .unwrap();
            }
            ArrayHelper::Push(ArrayTarget::Typed(ArrayId(id))) => {
                let elem_ty = format_val_type(self.module.arrays[id].elem_wasm);
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_{id})) (param $val {elem_ty}) (result (ref $arr_{id}))\n\
                     \x20   (local $la i32)\n\
                     \x20   (local $total i64)\n\
                     \x20   (local $dst (ref null $arr_{id}))\n\
                     \x20   (local.set $la (array.len (local.get $a)))\n\
                     \x20   (local.set $total (i64.add (i64.extend_i32_u (local.get $la)) (i64.const 1)))\n\
                     \x20   (if (i64.gt_s (local.get $total) (i64.const 2147483647))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (local.set $dst (array.new_default $arr_{id} (i32.wrap_i64 (local.get $total))))\n\
                     \x20   (array.copy $arr_{id} $arr_{id} (ref.as_non_null (local.get $dst)) (i32.const 0) (local.get $a) (i32.const 0) (local.get $la))\n\
                     \x20   (array.set $arr_{id} (ref.as_non_null (local.get $dst)) (local.get $la) (local.get $val))\n\
                     \x20   (ref.as_non_null (local.get $dst)))\n"
                )
                .unwrap();
            }
            ArrayHelper::Push(ArrayTarget::Unit) => {
                writeln!(
                    self.out,
                    "  (func {fname} (param $a (ref $arr_unit)) (result (ref $arr_unit))\n\
                     \x20   (local $total i64)\n\
                     \x20   (local.set $total (i64.add (i64.extend_i32_u (struct.get $arr_unit $len (local.get $a))) (i64.const 1)))\n\
                     \x20   (if (i64.gt_s (local.get $total) (i64.const 2147483647))\n\
                     \x20     (then (unreachable)))\n\
                     \x20   (struct.new $arr_unit (i32.wrap_i64 (local.get $total))))\n"
                )
                .unwrap();
            }
        }
    }
}
