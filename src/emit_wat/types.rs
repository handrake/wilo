use std::fmt::Write;

use crate::lower::{
    AdtId, ArrayHelper, ArrayId, ArrayTarget, RecordId, SigId, TupleId, WasmValType,
};

use super::WatEmitter;

impl<'a> WatEmitter<'a> {
    pub(super) fn emit_types(&mut self) {
        // 1. Unified WasmGC `rec` group (supertypes before subtypes) so arbitrary
        // recursion across ADTs, records, tuples, arrays, strings, and closures validates.
        let has_types = !self.module.closure_sigs.is_empty()
            || self.module.uses_strings
            || self.module.uses_bytes
            || self.module.uses_bytes_builder
            || self.module.uses_unit_array
            || !self.module.arrays.is_empty()
            || !self.module.tuples.is_empty()
            || !self.module.records.is_empty()
            || !self.module.adts.is_empty();

        if has_types {
            writeln!(self.out, "  (rec").unwrap();

            // 1a. Closure base structs and typed function signatures
            for sig in &self.module.closure_sigs {
                let sid = sig.id.0;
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
            }

            // 1b. Built-in UTF-8 string array type
            if self.module.uses_strings {
                writeln!(self.out, "    (type $str (array (mut i8)))").unwrap();
            }

            // 1b'. Built-in `bytes` and `bytes-builder` types
            if self.module.uses_bytes || self.module.uses_bytes_builder {
                writeln!(self.out, "    (type $bytes (array (mut i8)))").unwrap();
            }
            if self.module.uses_bytes_builder {
                writeln!(
                    self.out,
                    "    (type $bytes_builder (struct (field $buf (mut (ref null $bytes))) (field $len (mut i32)) (field $frozen (mut i32))))"
                )
                .unwrap();
            }

            // 1c. Monomorphized array types
            for arr in &self.module.arrays {
                writeln!(
                    self.out,
                    "    (type $arr_{} (array (mut {})))",
                    arr.id.0,
                    format_local_type(arr.elem_wasm)
                )
                .unwrap();
            }
            if self.module.uses_unit_array {
                writeln!(self.out, "    (type $arr_unit (struct (field $len i32)))").unwrap();
            }

            // 1d. Tuple structs
            for tup in &self.module.tuples {
                write!(self.out, "    (type $tup_{} (struct", tup.id.0).unwrap();
                for (i, fty) in tup.fields.iter().enumerate() {
                    write!(self.out, " (field $f{i} {})", format_val_type(*fty)).unwrap();
                }
                writeln!(self.out, "))").unwrap();
            }

            // 1e. Record structs
            for rec in &self.module.records {
                write!(self.out, "    (type $rec_{} (struct", rec.id.0).unwrap();
                for (i, fty) in rec.fields.iter().enumerate() {
                    write!(self.out, " (field $f{i} {})", format_val_type(*fty)).unwrap();
                }
                writeln!(self.out, "))").unwrap();
            }

            // 1f. ADT base structs
            for adt in &self.module.adts {
                writeln!(self.out, "    (type $adt_{} (sub (struct)))", adt.id.0).unwrap();
            }

            // 1g. ADT variant subtypes
            for adt in &self.module.adts {
                let aid = adt.id.0;
                for (v_idx, v) in adt.variants.iter().enumerate() {
                    write!(
                        self.out,
                        "    (type $adt_{aid}_v{v_idx} (sub final $adt_{aid} (struct"
                    )
                    .unwrap();
                    for (i, fty) in v.fields.iter().enumerate() {
                        write!(self.out, " (field $f{i} {})", format_val_type(*fty)).unwrap();
                    }
                    writeln!(self.out, ")))").unwrap();
                }
            }

            // 1h. Closure subtypes
            for sub in &self.module.closure_subtypes {
                let sub_id = sub.id.0;
                let sid = sub.sig_id.0;
                write!(
                    self.out,
                    "    (type $clo_sub_{sub_id} (sub final $clo_{sid} (struct (field $code (ref $fn_{sid}))"
                )
                .unwrap();
                for (i, field) in sub.fields.iter().enumerate() {
                    if field.mutable_nullable {
                        write!(
                            self.out,
                            " (field $cap{i} (mut {}))",
                            format_local_type(field.ty)
                        )
                        .unwrap();
                    } else {
                        write!(self.out, " (field $cap{i} {})", format_val_type(field.ty)).unwrap();
                    }
                }
                writeln!(self.out, ")))").unwrap();
            }

            writeln!(self.out, "  )\n").unwrap();
        }
    }
}

pub(super) fn array_helper_name(helper: ArrayHelper) -> String {
    let prefix = |t: ArrayTarget| match t {
        ArrayTarget::Typed(ArrayId(id)) => format!("$arr_{id}"),
        ArrayTarget::Unit => "$arr_unit".to_string(),
    };
    match helper {
        ArrayHelper::Make(t) => format!("{}_make", prefix(t)),
        ArrayHelper::Clone(t) => format!("{}_clone", prefix(t)),
        ArrayHelper::Init(t, SigId(sid)) => format!("{}_init_s{sid}", prefix(t)),
        ArrayHelper::Get(t) => format!("{}_get", prefix(t)),
        ArrayHelper::Set(t) => format!("{}_set", prefix(t)),
        ArrayHelper::SetInPlace(t) => format!("{}_set_mut", prefix(t)),
        ArrayHelper::SwapInPlace(t) => format!("{}_swap_mut", prefix(t)),
        ArrayHelper::Slice(t) => format!("{}_slice", prefix(t)),
        ArrayHelper::Concat(t) => format!("{}_concat", prefix(t)),
        ArrayHelper::Push(t) => format!("{}_push", prefix(t)),
        ArrayHelper::Insert(t) => format!("{}_insert", prefix(t)),
        ArrayHelper::Remove(t) => format!("{}_remove", prefix(t)),
    }
}

fn format_wat_byte(b: u8) -> ([u8; 3], usize) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    if (0x20..=0x7e).contains(&b) && b != b'"' && b != b'\\' {
        ([b, 0, 0], 1)
    } else {
        ([b'\\', HEX[(b >> 4) as usize], HEX[(b & 0x0f) as usize]], 3)
    }
}

pub(super) fn format_wat_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let (enc, len) = format_wat_byte(b);
        for &eb in &enc[..len] {
            out.push(eb as char);
        }
    }
    out
}

pub(super) fn format_heap_type(ty: WasmValType) -> String {
    match ty {
        WasmValType::ClosureRef(SigId(id)) => format!("$clo_{id}"),
        WasmValType::TupleRef(TupleId(id)) => format!("$tup_{id}"),
        WasmValType::RecordRef(RecordId(id)) => format!("$rec_{id}"),
        WasmValType::AdtRef(AdtId(id)) => format!("$adt_{id}"),
        WasmValType::AdtVariantRef(AdtId(id), v) => format!("$adt_{id}_v{v}"),
        WasmValType::StrRef => "$str".into(),
        WasmValType::BytesRef => "$bytes".into(),
        WasmValType::BytesBuilderRef => "$bytes_builder".into(),
        WasmValType::ArrayRef(ArrayId(id)) => format!("$arr_{id}"),
        WasmValType::UnitArrayRef => "$arr_unit".into(),
        _ => unreachable!("non-GC type `{ty:?}` has no heap type"),
    }
}

pub(super) fn format_val_type(ty: WasmValType) -> String {
    match ty {
        WasmValType::I32 => "i32".into(),
        WasmValType::I64 => "i64".into(),
        WasmValType::F32 => "f32".into(),
        WasmValType::F64 => "f64".into(),
        WasmValType::ClosureRef(SigId(id)) => format!("(ref $clo_{id})"),
        WasmValType::TupleRef(TupleId(id)) => format!("(ref $tup_{id})"),
        WasmValType::RecordRef(RecordId(id)) => format!("(ref $rec_{id})"),
        WasmValType::AdtRef(AdtId(id)) => format!("(ref $adt_{id})"),
        WasmValType::AdtVariantRef(AdtId(id), v) => format!("(ref $adt_{id}_v{v})"),
        WasmValType::StrRef => "(ref $str)".into(),
        WasmValType::BytesRef => "(ref $bytes)".into(),
        WasmValType::BytesBuilderRef => "(ref $bytes_builder)".into(),
        WasmValType::ArrayRef(ArrayId(id)) => format!("(ref $arr_{id})"),
        WasmValType::UnitArrayRef => "(ref $arr_unit)".into(),
    }
}

pub(super) fn format_local_type(ty: WasmValType) -> String {
    match ty {
        WasmValType::I32 => "i32".into(),
        WasmValType::I64 => "i64".into(),
        WasmValType::F32 => "f32".into(),
        WasmValType::F64 => "f64".into(),
        WasmValType::ClosureRef(SigId(id)) => format!("(ref null $clo_{id})"),
        WasmValType::TupleRef(TupleId(id)) => format!("(ref null $tup_{id})"),
        WasmValType::RecordRef(RecordId(id)) => format!("(ref null $rec_{id})"),
        WasmValType::AdtRef(AdtId(id)) => format!("(ref null $adt_{id})"),
        WasmValType::AdtVariantRef(AdtId(id), v) => format!("(ref null $adt_{id}_v{v})"),
        WasmValType::StrRef => "(ref null $str)".into(),
        WasmValType::BytesRef => "(ref null $bytes)".into(),
        WasmValType::BytesBuilderRef => "(ref null $bytes_builder)".into(),
        WasmValType::ArrayRef(ArrayId(id)) => format!("(ref null $arr_{id})"),
        WasmValType::UnitArrayRef => "(ref null $arr_unit)".into(),
    }
}

pub(super) fn format_f32(v: f32) -> String {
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

pub(super) fn format_f64(v: f64) -> String {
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

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    fn is_lower_hex(b: u8) -> bool {
        b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
    }

    fn hex_val(b: u8) -> u8 {
        if b.is_ascii_digit() {
            b - b'0'
        } else {
            10 + (b - b'a')
        }
    }

    #[kani::proof]
    fn verify_format_wat_byte_exhaustive() {
        let b: u8 = kani::any();
        let (enc, len) = format_wat_byte(b);

        assert!(len == 1 || len == 3);
        if len == 1 {
            kani::cover!(true, "plain printable ASCII byte");
            assert!((0x20..=0x7e).contains(&enc[0]));
            assert!(enc[0] != b'"' && enc[0] != b'\\');
            assert_eq!(enc[0], b);
        } else {
            kani::cover!(true, "hex-escaped byte");
            assert_eq!(enc[0], b'\\');
            assert!(is_lower_hex(enc[1]));
            assert!(is_lower_hex(enc[2]));
            // Exact round-trip decoding of the emitted \xx escape
            let decoded = (hex_val(enc[1]) << 4) | hex_val(enc[2]);
            assert_eq!(decoded, b);
        }
    }
}
