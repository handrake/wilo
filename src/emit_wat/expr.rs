use std::collections::HashSet;
use std::fmt::Write;

use crate::lower::{
    ArrayId, ArrayTarget, LocalId, LoweredExpr, LoweredExprKind, LoweredPattern, StrLitId,
};
use crate::typecheck::Builtin;
use crate::types::ConcreteType;

use super::WatEmitter;
use super::types::{array_helper_name, format_f32, format_f64, format_heap_type, format_val_type};

impl<'a> WatEmitter<'a> {
    pub(super) fn emit_local_get(
        &mut self,
        lid: LocalId,
        nullable_locals: &HashSet<LocalId>,
        indent: usize,
    ) {
        self.indent(indent);
        writeln!(self.out, "local.get $l{}", lid.0).unwrap();
        if nullable_locals.contains(&lid) {
            self.indent(indent);
            self.out.push_str("ref.as_non_null\n");
        }
    }

    pub(super) fn emit_seq(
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
            LoweredExprKind::StrLit(StrLitId(id)) => {
                self.indent(indent);
                writeln!(self.out, "global.get $g_str_{id}").unwrap();
                self.indent(indent);
                self.out.push_str("ref.as_non_null\n");
            }
            LoweredExprKind::NullRef(wty) => {
                self.indent(indent);
                writeln!(self.out, "ref.null {}", format_heap_type(*wty)).unwrap();
            }
            LoweredExprKind::LocalGet(lid) => {
                self.emit_local_get(*lid, nullable_locals, indent);
            }
            LoweredExprKind::LoadCapture {
                env_local,
                subtype_id,
                field_index,
                nullable,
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
                if *nullable {
                    self.indent(indent);
                    self.out.push_str("ref.as_non_null\n");
                }
            }
            LoweredExprKind::MakeArray { target, args } => {
                for arg in args {
                    self.emit_expr(arg, false, nullable_locals, indent);
                }
                match target {
                    ArrayTarget::Typed(ArrayId(id)) => {
                        self.indent(indent);
                        writeln!(self.out, "array.new_fixed $arr_{id} {}", args.len()).unwrap();
                    }
                    ArrayTarget::Unit => {
                        self.indent(indent);
                        writeln!(self.out, "i32.const {}", args.len()).unwrap();
                        self.indent(indent);
                        self.out.push_str("struct.new $arr_unit\n");
                    }
                }
            }
            LoweredExprKind::ArrayLen { target, arg } => {
                self.emit_expr(arg, false, nullable_locals, indent);
                match target {
                    ArrayTarget::Typed(_) => {
                        self.indent(indent);
                        self.out.push_str("array.len\n");
                    }
                    ArrayTarget::Unit => {
                        self.indent(indent);
                        self.out.push_str("struct.get $arr_unit $len\n");
                    }
                }
                self.indent(indent);
                self.out.push_str("i64.extend_i32_u\n");
            }
            LoweredExprKind::ArrayHelperCall { helper, args } => {
                for arg in args {
                    self.emit_expr(arg, false, nullable_locals, indent);
                }
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} {}", array_helper_name(*helper)).unwrap();
            }
            LoweredExprKind::MakeTuple { tuple_id, args } => {
                for arg in args {
                    self.emit_expr(arg, false, nullable_locals, indent);
                }
                self.indent(indent);
                writeln!(self.out, "struct.new $tup_{}", tuple_id.0).unwrap();
            }
            LoweredExprKind::TupleGet {
                target,
                tuple_id,
                wasm_field_idx,
            } => {
                self.emit_expr(target, false, nullable_locals, indent);
                self.indent(indent);
                if let Some(wf) = wasm_field_idx {
                    writeln!(self.out, "struct.get $tup_{} $f{wf}", tuple_id.0).unwrap();
                } else {
                    self.out.push_str("drop\n");
                }
            }
            LoweredExprKind::MakeRecord { record_id, args } => {
                for arg in args {
                    self.emit_expr(arg, false, nullable_locals, indent);
                }
                self.indent(indent);
                writeln!(self.out, "struct.new $rec_{}", record_id.0).unwrap();
            }
            LoweredExprKind::RecordGet {
                target,
                record_id,
                wasm_field_idx,
            } => {
                self.emit_expr(target, false, nullable_locals, indent);
                self.indent(indent);
                if let Some(wf) = wasm_field_idx {
                    writeln!(self.out, "struct.get $rec_{} $f{wf}", record_id.0).unwrap();
                } else {
                    self.out.push_str("drop\n");
                }
            }
            LoweredExprKind::MakeVariant {
                adt_id,
                variant_idx,
                args,
            } => {
                for arg in args {
                    self.emit_expr(arg, false, nullable_locals, indent);
                }
                self.indent(indent);
                writeln!(self.out, "struct.new $adt_{}_v{variant_idx}", adt_id.0).unwrap();
            }
            LoweredExprKind::Match {
                scrutinee,
                scrutinee_local,
                arms,
            } => {
                self.emit_expr(scrutinee, false, nullable_locals, indent);
                if let Some(slid) = scrutinee_local {
                    self.indent(indent);
                    writeln!(self.out, "local.set $l{}", slid.0).unwrap();
                }

                let match_id = self.next_label();
                let end_label = format!("$m{match_id}");
                self.indent(indent);
                if let Some(res) = expr.wasm_ty {
                    writeln!(
                        self.out,
                        "block {end_label} (result {})",
                        format_val_type(res)
                    )
                    .unwrap();
                } else {
                    writeln!(self.out, "block {end_label}").unwrap();
                }

                for (arm_idx, arm) in arms.iter().enumerate() {
                    let fail_label = format!("$f{match_id}_{arm_idx}");
                    self.indent(indent + 2);
                    writeln!(self.out, "block {fail_label}").unwrap();

                    self.emit_pattern(
                        &arm.pattern,
                        *scrutinee_local,
                        &fail_label,
                        nullable_locals,
                        indent + 4,
                    );
                    self.emit_seq(&arm.body, in_tail, nullable_locals, indent + 4);
                    self.indent(indent + 4);
                    writeln!(self.out, "br {end_label}").unwrap();

                    self.indent(indent + 2);
                    self.out.push_str("end\n");
                }

                self.indent(indent + 2);
                self.out.push_str("unreachable\n");
                self.indent(indent);
                self.out.push_str("end\n");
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
            LoweredExprKind::LetRec {
                allocs,
                backpatches,
                body,
            } => {
                // Phase 1: allocate all closures (sibling capture slots start as null)
                for (lid, subtype_id, func_id, captures) in allocs {
                    self.indent(indent);
                    writeln!(self.out, "ref.func {}", self.func_wat_name(*func_id)).unwrap();
                    for cap in captures {
                        self.emit_expr(cap, false, nullable_locals, indent);
                    }
                    self.indent(indent);
                    writeln!(self.out, "struct.new $clo_sub_{}", subtype_id.0).unwrap();
                    self.indent(indent);
                    writeln!(self.out, "local.set $l{}", lid.0).unwrap();
                }
                // Phase 2: backpatch sibling capture fields before body runs
                for (target_lid, subtype_id, cap_idx, source_lid) in backpatches {
                    self.emit_local_get(*target_lid, nullable_locals, indent);
                    self.indent(indent);
                    writeln!(self.out, "ref.cast (ref $clo_sub_{})", subtype_id.0).unwrap();
                    self.indent(indent);
                    writeln!(self.out, "local.get $l{}", source_lid.0).unwrap();
                    self.indent(indent);
                    writeln!(
                        self.out,
                        "struct.set $clo_sub_{} $cap{cap_idx}",
                        subtype_id.0
                    )
                    .unwrap();
                }
                // Phase 3: evaluate body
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
                self.emit_expr(callee, false, nullable_locals, indent);
                self.indent(indent);
                writeln!(self.out, "local.set $l{}", callee_local.0).unwrap();

                self.emit_local_get(*callee_local, nullable_locals, indent);

                for arg in args {
                    self.emit_expr(arg, false, nullable_locals, indent);
                }

                self.emit_local_get(*callee_local, nullable_locals, indent);
                self.indent(indent);
                writeln!(self.out, "struct.get $clo_{} $code", sig_id.0).unwrap();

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

    fn emit_pattern(
        &mut self,
        pat: &LoweredPattern,
        target: Option<LocalId>,
        fail_label: &str,
        nullable_locals: &HashSet<LocalId>,
        indent: usize,
    ) {
        match pat {
            LoweredPattern::Wildcard | LoweredPattern::Bind(None) => {}
            LoweredPattern::Bind(Some(dst)) => {
                let src = target.expect("non-unit pattern binding requires target local");
                self.emit_local_get(src, nullable_locals, indent);
                self.indent(indent);
                writeln!(self.out, "local.set $l{}", dst.0).unwrap();
            }
            LoweredPattern::I32Lit(v) => {
                let src = target.expect("i32 literal pattern requires target local");
                self.emit_local_get(src, nullable_locals, indent);
                self.indent(indent);
                writeln!(self.out, "i32.const {v}").unwrap();
                self.indent(indent);
                self.out.push_str("i32.ne\n");
                self.indent(indent);
                writeln!(self.out, "br_if {fail_label}").unwrap();
            }
            LoweredPattern::I64Lit(v) => {
                let src = target.expect("i64 literal pattern requires target local");
                self.emit_local_get(src, nullable_locals, indent);
                self.indent(indent);
                writeln!(self.out, "i64.const {v}").unwrap();
                self.indent(indent);
                self.out.push_str("i64.ne\n");
                self.indent(indent);
                writeln!(self.out, "br_if {fail_label}").unwrap();
            }
            LoweredPattern::F32Lit(v) => {
                let src = target.expect("f32 literal pattern requires target local");
                self.emit_local_get(src, nullable_locals, indent);
                self.indent(indent);
                writeln!(self.out, "f32.const {}", format_f32(*v)).unwrap();
                self.indent(indent);
                self.out.push_str("f32.ne\n");
                self.indent(indent);
                writeln!(self.out, "br_if {fail_label}").unwrap();
            }
            LoweredPattern::F64Lit(v) => {
                let src = target.expect("f64 literal pattern requires target local");
                self.emit_local_get(src, nullable_locals, indent);
                self.indent(indent);
                writeln!(self.out, "f64.const {}", format_f64(*v)).unwrap();
                self.indent(indent);
                self.out.push_str("f64.ne\n");
                self.indent(indent);
                writeln!(self.out, "br_if {fail_label}").unwrap();
            }
            LoweredPattern::StrLit(StrLitId(id)) => {
                let src = target.expect("str literal pattern requires target local");
                self.emit_local_get(src, nullable_locals, indent);
                self.indent(indent);
                writeln!(self.out, "global.get $g_str_{id}").unwrap();
                self.indent(indent);
                self.out.push_str("ref.as_non_null\n");
                self.indent(indent);
                self.out.push_str("call $str_eq\n");
                self.indent(indent);
                self.out.push_str("i32.eqz\n");
                self.indent(indent);
                writeln!(self.out, "br_if {fail_label}").unwrap();
            }
            LoweredPattern::Tuple { tuple_id, fields } => {
                let src = target.expect("tuple pattern requires target local");
                let struct_name = format!("$tup_{}", tuple_id.0);
                self.emit_struct_subpatterns(
                    src,
                    &struct_name,
                    fields,
                    fail_label,
                    nullable_locals,
                    indent,
                );
            }
            LoweredPattern::Record { record_id, fields } => {
                let src = target.expect("record pattern requires target local");
                let struct_name = format!("$rec_{}", record_id.0);
                self.emit_struct_subpatterns(
                    src,
                    &struct_name,
                    fields,
                    fail_label,
                    nullable_locals,
                    indent,
                );
            }
            LoweredPattern::Variant {
                adt_id,
                variant_idx,
                casted_local,
                fields,
            } => {
                let src = target.expect("variant pattern requires target local");
                let aid = adt_id.0;
                let cast_lbl = format!("$c{}", self.next_label());
                let variant_ty = format!("$adt_{aid}_v{variant_idx}");

                self.indent(indent);
                writeln!(self.out, "block {cast_lbl} (result (ref {variant_ty}))").unwrap();
                self.emit_local_get(src, nullable_locals, indent + 2);
                self.indent(indent + 2);
                writeln!(
                    self.out,
                    "br_on_cast {cast_lbl} (ref $adt_{aid}) (ref {variant_ty})"
                )
                .unwrap();
                self.indent(indent + 2);
                self.out.push_str("drop\n");
                self.indent(indent + 2);
                writeln!(self.out, "br {fail_label}").unwrap();
                self.indent(indent);
                self.out.push_str("end\n");

                if let Some(clid) = casted_local {
                    self.indent(indent);
                    writeln!(self.out, "local.set $l{}", clid.0).unwrap();
                    self.emit_struct_subpatterns(
                        *clid,
                        &variant_ty,
                        fields,
                        fail_label,
                        nullable_locals,
                        indent,
                    );
                } else {
                    self.indent(indent);
                    self.out.push_str("drop\n");
                    // Still recurse into any unit sub-patterns (no-op)
                    for (_, _, sp) in fields {
                        self.emit_pattern(sp, None, fail_label, nullable_locals, indent);
                    }
                }
            }
        }
    }

    fn emit_struct_subpatterns(
        &mut self,
        struct_local: LocalId,
        struct_name: &str,
        fields: &[(Option<usize>, Option<LocalId>, LoweredPattern)],
        fail_label: &str,
        nullable_locals: &HashSet<LocalId>,
        indent: usize,
    ) {
        for (wf_opt, sub_local_opt, sub_pat) in fields {
            if matches!(sub_pat, LoweredPattern::Wildcard) {
                continue;
            }
            match (wf_opt, sub_local_opt) {
                (Some(wf), Some(sub_lid)) => {
                    self.emit_local_get(struct_local, nullable_locals, indent);
                    self.indent(indent);
                    writeln!(self.out, "struct.get {struct_name} $f{wf}").unwrap();
                    self.indent(indent);
                    writeln!(self.out, "local.set $l{}", sub_lid.0).unwrap();
                    self.emit_pattern(sub_pat, Some(*sub_lid), fail_label, nullable_locals, indent);
                }
                _ => {
                    self.emit_pattern(sub_pat, None, fail_label, nullable_locals, indent);
                }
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
            Builtin::Unreachable => {
                self.indent(indent);
                self.out.push_str("unreachable\n");
            }
            Builtin::StrLen => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                self.out.push_str("array.len\n");
                self.indent(indent);
                self.out.push_str("i64.extend_i32_u\n");
            }
            Builtin::StrByteAt => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $str_byte_at").unwrap();
            }
            Builtin::StrConcat => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $str_concat").unwrap();
            }
            Builtin::StrSlice => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.emit_expr(&args[2], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $str_slice").unwrap();
            }
            Builtin::PrintStr => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $print_str").unwrap();
            }
            Builtin::Println => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $println").unwrap();
            }
            Builtin::BytesEmpty => {
                self.indent(indent);
                self.out.push_str("i32.const 0\n");
                self.indent(indent);
                self.out.push_str("array.new_default $bytes\n");
            }
            Builtin::BytesLen => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                self.out.push_str("array.len\n");
                self.indent(indent);
                self.out.push_str("i64.extend_i32_u\n");
            }
            Builtin::BytesGet
            | Builtin::BytesGetI32Le
            | Builtin::BytesGetI32Be
            | Builtin::BytesGetI64Le
            | Builtin::BytesGetI64Be
            | Builtin::BytesSlice
            | Builtin::BytesConcat
            | Builtin::BytesFromStr
            | Builtin::BytesValidUtf8
            | Builtin::BytesToStr
            | Builtin::BytesMakeUniq
            | Builtin::BytesCloneUniq
            | Builtin::BytesSetInPlace
            | Builtin::BytesSwapInPlace
            | Builtin::BytesBuilderNew
            | Builtin::BytesBuilderWithCapacity
            | Builtin::BytesBuilderZeroed
            | Builtin::BytesBuilderLen
            | Builtin::BytesBuilderGet
            | Builtin::BytesBuilderSet
            | Builtin::BytesBuilderSetI32Le
            | Builtin::BytesBuilderSetI32Be
            | Builtin::BytesBuilderSetI64Le
            | Builtin::BytesBuilderSetI64Be
            | Builtin::BytesBuilderPush
            | Builtin::BytesBuilderPushBytes
            | Builtin::BytesBuilderPushI32Le
            | Builtin::BytesBuilderPushI32Be
            | Builtin::BytesBuilderPushI64Le
            | Builtin::BytesBuilderPushI64Be
            | Builtin::BytesBuilderFreeze => {
                for arg in args {
                    self.emit_expr(arg, false, nullable_locals, indent);
                }
                let helper = match builtin {
                    Builtin::BytesGet => "$bytes_get",
                    Builtin::BytesGetI32Le => "$bytes_get_i32_le",
                    Builtin::BytesGetI32Be => "$bytes_get_i32_be",
                    Builtin::BytesGetI64Le => "$bytes_get_i64_le",
                    Builtin::BytesGetI64Be => "$bytes_get_i64_be",
                    Builtin::BytesSlice => "$bytes_slice",
                    Builtin::BytesConcat => "$bytes_concat",
                    Builtin::BytesFromStr => "$bytes_from_str",
                    Builtin::BytesValidUtf8 => "$bytes_valid_utf8",
                    Builtin::BytesToStr => "$bytes_to_str",
                    Builtin::BytesMakeUniq => "$bytes_make",
                    Builtin::BytesCloneUniq => "$bytes_clone",
                    Builtin::BytesSetInPlace => "$bytes_set_mut",
                    Builtin::BytesSwapInPlace => "$bytes_swap_mut",
                    Builtin::BytesBuilderNew => "$bytes_builder_new",
                    Builtin::BytesBuilderWithCapacity => "$bytes_builder_with_capacity",
                    Builtin::BytesBuilderZeroed => "$bytes_builder_zeroed",
                    Builtin::BytesBuilderLen => "$bytes_builder_len",
                    Builtin::BytesBuilderGet => "$bytes_builder_get",
                    Builtin::BytesBuilderSet => "$bytes_builder_set",
                    Builtin::BytesBuilderSetI32Le => "$bytes_builder_set_i32_le",
                    Builtin::BytesBuilderSetI32Be => "$bytes_builder_set_i32_be",
                    Builtin::BytesBuilderSetI64Le => "$bytes_builder_set_i64_le",
                    Builtin::BytesBuilderSetI64Be => "$bytes_builder_set_i64_be",
                    Builtin::BytesBuilderPush => "$bytes_builder_push",
                    Builtin::BytesBuilderPushBytes => "$bytes_builder_push_bytes",
                    Builtin::BytesBuilderPushI32Le => "$bytes_builder_push_i32_le",
                    Builtin::BytesBuilderPushI32Be => "$bytes_builder_push_i32_be",
                    Builtin::BytesBuilderPushI64Le => "$bytes_builder_push_i64_le",
                    Builtin::BytesBuilderPushI64Be => "$bytes_builder_push_i64_be",
                    Builtin::BytesBuilderFreeze => "$bytes_builder_freeze",
                    _ => unreachable!(),
                };
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} {helper}").unwrap();
            }
            Builtin::Eq if *operand_ty == ConcreteType::Bytes => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $bytes_eq").unwrap();
            }
            Builtin::Ne if *operand_ty == ConcreteType::Bytes => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                self.out.push_str("call $bytes_eq\n");
                self.indent(indent);
                self.out.push_str("i32.eqz\n");
            }
            Builtin::Lt | Builtin::Le | Builtin::Gt | Builtin::Ge
                if *operand_ty == ConcreteType::Bytes =>
            {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                self.out.push_str("call $bytes_cmp\n");
                self.indent(indent);
                self.out.push_str("i32.const 0\n");
                self.indent(indent);
                let cmp = match builtin {
                    Builtin::Lt => "i32.lt_s",
                    Builtin::Le => "i32.le_s",
                    Builtin::Gt => "i32.gt_s",
                    Builtin::Ge => "i32.ge_s",
                    _ => unreachable!(),
                };
                writeln!(self.out, "{cmp}").unwrap();
            }
            Builtin::Eq if *operand_ty == ConcreteType::Str => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $str_eq").unwrap();
            }
            Builtin::Ne if *operand_ty == ConcreteType::Str => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                self.out.push_str("call $str_eq\n");
                self.indent(indent);
                self.out.push_str("i32.eqz\n");
            }
            Builtin::Lt | Builtin::Le | Builtin::Gt | Builtin::Ge
                if *operand_ty == ConcreteType::Str =>
            {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                self.out.push_str("call $str_cmp\n");
                self.indent(indent);
                self.out.push_str("i32.const 0\n");
                self.indent(indent);
                let cmp = match builtin {
                    Builtin::Lt => "i32.lt_s",
                    Builtin::Le => "i32.le_s",
                    Builtin::Gt => "i32.gt_s",
                    Builtin::Ge => "i32.ge_s",
                    _ => unreachable!(),
                };
                writeln!(self.out, "{cmp}").unwrap();
            }
            Builtin::Not => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                self.out.push_str("i32.eqz\n");
            }
            Builtin::Hash => match operand_ty {
                ConcreteType::I64 => {
                    self.emit_expr(&args[0], false, nullable_locals, indent);
                    self.indent(indent);
                    let op = if in_tail { "return_call" } else { "call" };
                    writeln!(self.out, "{op} $hash_i64").unwrap();
                }
                ConcreteType::I32 | ConcreteType::Bool | ConcreteType::Char => {
                    self.emit_expr(&args[0], false, nullable_locals, indent);
                    self.indent(indent);
                    self.out.push_str("i64.extend_i32_u\n");
                    self.indent(indent);
                    let op = if in_tail { "return_call" } else { "call" };
                    writeln!(self.out, "{op} $hash_i64").unwrap();
                }
                ConcreteType::Unit => {
                    self.emit_expr(&args[0], false, nullable_locals, indent);
                    self.indent(indent);
                    self.out.push_str("i64.const 0\n");
                }
                ConcreteType::Str => {
                    self.emit_expr(&args[0], false, nullable_locals, indent);
                    self.indent(indent);
                    let op = if in_tail { "return_call" } else { "call" };
                    writeln!(self.out, "{op} $hash_str").unwrap();
                }
                ConcreteType::Bytes => {
                    self.emit_expr(&args[0], false, nullable_locals, indent);
                    self.indent(indent);
                    let op = if in_tail { "return_call" } else { "call" };
                    writeln!(self.out, "{op} $hash_bytes").unwrap();
                }
                _ => unreachable!("invalid operand type for hash: {operand_ty}"),
            },
            Builtin::CharToI32 => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
            }
            Builtin::I32ToChar => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                writeln!(self.out, "{op} $i32_to_char").unwrap();
            }
            Builtin::I32ToI64
            | Builtin::I32ToI64U
            | Builtin::I64ToI32
            | Builtin::I32ToF32
            | Builtin::I32ToF64
            | Builtin::I64ToF32
            | Builtin::I64ToF64
            | Builtin::F32ToF64
            | Builtin::F64ToF32
            | Builtin::F32ToI32
            | Builtin::F32ToI64
            | Builtin::F64ToI32
            | Builtin::F64ToI64 => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                let instr = match builtin {
                    Builtin::I32ToI64 => "i64.extend_i32_s",
                    Builtin::I32ToI64U => "i64.extend_i32_u",
                    Builtin::I64ToI32 => "i32.wrap_i64",
                    Builtin::I32ToF32 => "f32.convert_i32_s",
                    Builtin::I32ToF64 => "f64.convert_i32_s",
                    Builtin::I64ToF32 => "f32.convert_i64_s",
                    Builtin::I64ToF64 => "f64.convert_i64_s",
                    Builtin::F32ToF64 => "f64.promote_f32",
                    Builtin::F64ToF32 => "f32.demote_f64",
                    Builtin::F32ToI32 => "i32.trunc_sat_f32_s",
                    Builtin::F32ToI64 => "i64.trunc_sat_f32_s",
                    Builtin::F64ToI32 => "i32.trunc_sat_f64_s",
                    Builtin::F64ToI64 => "i64.trunc_sat_f64_s",
                    _ => unreachable!(),
                };
                self.indent(indent);
                writeln!(self.out, "{instr}").unwrap();
            }
            Builtin::Sqrt | Builtin::Floor | Builtin::Ceil | Builtin::Trunc | Builtin::Nearest => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                let instr = match (builtin, operand_ty) {
                    (Builtin::Sqrt, ConcreteType::F32) => "f32.sqrt",
                    (Builtin::Sqrt, ConcreteType::F64) => "f64.sqrt",
                    (Builtin::Floor, ConcreteType::F32) => "f32.floor",
                    (Builtin::Floor, ConcreteType::F64) => "f64.floor",
                    (Builtin::Ceil, ConcreteType::F32) => "f32.ceil",
                    (Builtin::Ceil, ConcreteType::F64) => "f64.ceil",
                    (Builtin::Trunc, ConcreteType::F32) => "f32.trunc",
                    (Builtin::Trunc, ConcreteType::F64) => "f64.trunc",
                    (Builtin::Nearest, ConcreteType::F32) => "f32.nearest",
                    (Builtin::Nearest, ConcreteType::F64) => "f64.nearest",
                    _ => unreachable!("invalid operand type for {builtin:?}: {operand_ty}"),
                };
                self.indent(indent);
                writeln!(self.out, "{instr}").unwrap();
            }
            Builtin::Abs => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                match operand_ty {
                    ConcreteType::I32 => writeln!(self.out, "{op} $i32_abs").unwrap(),
                    ConcreteType::I64 => writeln!(self.out, "{op} $i64_abs").unwrap(),
                    ConcreteType::F32 => self.out.push_str("f32.abs\n"),
                    ConcreteType::F64 => self.out.push_str("f64.abs\n"),
                    _ => unreachable!("invalid operand type for abs: {operand_ty}"),
                }
            }
            Builtin::Min | Builtin::Max
                if matches!(operand_ty, ConcreteType::I32 | ConcreteType::I64) =>
            {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                self.emit_expr(&args[1], false, nullable_locals, indent);
                self.indent(indent);
                let op = if in_tail { "return_call" } else { "call" };
                let helper = match (builtin, operand_ty) {
                    (Builtin::Min, ConcreteType::I32) => "$i32_min",
                    (Builtin::Max, ConcreteType::I32) => "$i32_max",
                    (Builtin::Min, ConcreteType::I64) => "$i64_min",
                    (Builtin::Max, ConcreteType::I64) => "$i64_max",
                    _ => unreachable!(),
                };
                writeln!(self.out, "{op} {helper}").unwrap();
            }
            Builtin::BitNot => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                match operand_ty {
                    ConcreteType::I32 => {
                        self.indent(indent);
                        self.out.push_str("i32.const -1\n");
                        self.indent(indent);
                        self.out.push_str("i32.xor\n");
                    }
                    ConcreteType::I64 => {
                        self.indent(indent);
                        self.out.push_str("i64.const -1\n");
                        self.indent(indent);
                        self.out.push_str("i64.xor\n");
                    }
                    _ => unreachable!("invalid operand type for bit-not: {operand_ty}"),
                }
            }
            Builtin::Clz | Builtin::Ctz | Builtin::Popcnt => {
                self.emit_expr(&args[0], false, nullable_locals, indent);
                let instr = match (builtin, operand_ty) {
                    (Builtin::Clz, ConcreteType::I32) => "i32.clz",
                    (Builtin::Clz, ConcreteType::I64) => "i64.clz",
                    (Builtin::Ctz, ConcreteType::I32) => "i32.ctz",
                    (Builtin::Ctz, ConcreteType::I64) => "i64.ctz",
                    (Builtin::Popcnt, ConcreteType::I32) => "i32.popcnt",
                    (Builtin::Popcnt, ConcreteType::I64) => "i64.popcnt",
                    _ => unreachable!("invalid operand type for {builtin:?}: {operand_ty}"),
                };
                self.indent(indent);
                writeln!(self.out, "{instr}").unwrap();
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

                    (Builtin::Min, ConcreteType::F32) => "f32.min",
                    (Builtin::Min, ConcreteType::F64) => "f64.min",
                    (Builtin::Max, ConcreteType::F32) => "f32.max",
                    (Builtin::Max, ConcreteType::F64) => "f64.max",

                    (Builtin::BitAnd, ConcreteType::I32) => "i32.and",
                    (Builtin::BitAnd, ConcreteType::I64) => "i64.and",
                    (Builtin::BitOr, ConcreteType::I32) => "i32.or",
                    (Builtin::BitOr, ConcreteType::I64) => "i64.or",
                    (Builtin::BitXor, ConcreteType::I32) => "i32.xor",
                    (Builtin::BitXor, ConcreteType::I64) => "i64.xor",
                    (Builtin::Shl, ConcreteType::I32) => "i32.shl",
                    (Builtin::Shl, ConcreteType::I64) => "i64.shl",
                    (Builtin::ShrU, ConcreteType::I32) => "i32.shr_u",
                    (Builtin::ShrU, ConcreteType::I64) => "i64.shr_u",
                    (Builtin::ShrS, ConcreteType::I32) => "i32.shr_s",
                    (Builtin::ShrS, ConcreteType::I64) => "i64.shr_s",
                    (Builtin::Rotl, ConcreteType::I32) => "i32.rotl",
                    (Builtin::Rotl, ConcreteType::I64) => "i64.rotl",
                    (Builtin::Rotr, ConcreteType::I32) => "i32.rotr",
                    (Builtin::Rotr, ConcreteType::I64) => "i64.rotr",

                    _ => unreachable!("unsupported builtin {builtin:?} for {operand_ty}"),
                };
                self.indent(indent);
                writeln!(self.out, "{instr}").unwrap();
            }
        }
    }
}
