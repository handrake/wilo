use std::collections::HashMap;

use crate::span::{CompileError, Span};
use crate::types::{ConcreteType, Constraint, Type, TypeVarId, sanitize_wat_ident};

use super::{
    AdtId, ArrayHelper, ArrayId, ArrayTarget, ClosureCaptureField, ClosureSig, ClosureSubtype,
    LoweredAdt, LoweredArray, LoweredRecord, LoweredTuple, LoweredVariant, Lowerer,
    MAX_TYPE_EXPANSION_DEPTH, RecordId, SigId, StrLitId, SubtypeId, TupleId, WasmValType,
};

/// Bounded recursion-depth counter guarding generic type interning against
/// runaway expansion (e.g. non-regular recursive types).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TypeDepthCounter {
    depth: usize,
}

impl TypeDepthCounter {
    pub(super) const fn new() -> Self {
        Self { depth: 0 }
    }

    pub(super) fn try_enter(&mut self) -> Result<usize, ()> {
        if self.depth >= MAX_TYPE_EXPANSION_DEPTH {
            return Err(());
        }
        let prev = self.depth;
        self.depth = prev + 1;
        Ok(prev)
    }

    pub(super) fn exit(&mut self, prev: usize) {
        debug_assert_eq!(self.depth, prev + 1);
        self.depth = prev;
    }

    #[cfg(kani)]
    fn depth(&self) -> usize {
        self.depth
    }
}

impl<'a> Lowerer<'a> {
    pub(super) fn intern_closure_sig(
        &mut self,
        params: &[ConcreteType],
        ret: &ConcreteType,
    ) -> Result<SigId, CompileError> {
        let mut wasm_params = Vec::new();
        for p in params {
            if let Some(w) = self.to_wasm_type(p)? {
                wasm_params.push(w);
            }
        }
        let wasm_ret = self.to_wasm_type(ret)?;
        let key = (wasm_params.clone(), wasm_ret);
        if let Some(&id) = self.sig_intern.get(&key) {
            return Ok(id);
        }
        let id = SigId(self.closure_sigs.len());
        self.closure_sigs.push(ClosureSig {
            id,
            params: wasm_params,
            ret: wasm_ret,
        });
        self.sig_intern.insert(key, id);
        Ok(id)
    }

    pub(super) fn alloc_subtype(
        &mut self,
        sig_id: SigId,
        fields: Vec<ClosureCaptureField>,
    ) -> SubtypeId {
        let id = SubtypeId(self.closure_subtypes.len());
        self.closure_subtypes
            .push(ClosureSubtype { id, sig_id, fields });
        id
    }

    pub(super) fn intern_str_lit(&mut self, s: &str) -> StrLitId {
        self.uses_strings = true;
        let bytes = s.as_bytes().to_vec();
        if let Some(&id) = self.str_lit_intern.get(&bytes) {
            return id;
        }
        let id = StrLitId(self.string_literals.len());
        self.string_literals.push(bytes.clone());
        self.str_lit_intern.insert(bytes, id);
        id
    }

    pub(super) fn intern_array_target(
        &mut self,
        elem: &ConcreteType,
    ) -> Result<ArrayTarget, CompileError> {
        if elem.is_unit() {
            self.uses_unit_array = true;
            return Ok(ArrayTarget::Unit);
        }
        if let Some(&id) = self.array_intern.get(elem) {
            return Ok(ArrayTarget::Typed(id));
        }
        let elem_wasm = self
            .to_wasm_type(elem)?
            .expect("non-unit array element must have Wasm type");
        // Lowering a recursive `elem` (e.g. `Json` containing `(array Json)`) may have
        // already interned `(array elem)`; re-check to avoid emitting duplicate array types.
        if let Some(&id) = self.array_intern.get(elem) {
            return Ok(ArrayTarget::Typed(id));
        }
        let id = ArrayId(self.arrays.len());
        self.arrays.push(LoweredArray { id, elem_wasm });
        self.array_intern.insert(elem.clone(), id);
        Ok(ArrayTarget::Typed(id))
    }

    pub(super) fn register_array_helper(&mut self, helper: ArrayHelper) {
        if self.array_helper_set.insert(helper) {
            self.array_helpers.push(helper);
        }
    }

    pub(super) fn intern_tuple(&mut self, elems: &[ConcreteType]) -> Result<TupleId, CompileError> {
        let key = elems.to_vec();
        if let Some(&id) = self.tuple_intern.get(&key) {
            return Ok(id);
        }
        let id = TupleId(self.tuples.len());
        self.tuples.push(LoweredTuple {
            id,
            fields: Vec::new(),
            field_map: Vec::new(),
        });
        self.tuple_intern.insert(key, id);

        let mut fields = Vec::new();
        let mut field_map = Vec::with_capacity(elems.len());
        for elem in elems {
            if let Some(wty) = self.to_wasm_type(elem)? {
                let fidx = fields.len();
                fields.push(wty);
                field_map.push(Some(fidx));
            } else {
                field_map.push(None);
            }
        }
        self.tuples[id.0].fields = fields;
        self.tuples[id.0].field_map = field_map;
        Ok(id)
    }

    fn with_type_depth<T, F>(&mut self, name: &str, span: Span, f: F) -> Result<T, CompileError>
    where
        F: FnOnce(&mut Self) -> Result<T, CompileError>,
    {
        let prev = self.type_depth.try_enter().map_err(|()| {
            CompileError::new(
                "lower",
                format!(
                    "type monomorphization exceeded maximum depth ({MAX_TYPE_EXPANSION_DEPTH}) while lowering `{name}`"
                ),
                span,
            )
        })?;
        let res = f(self);
        self.type_depth.exit(prev);
        res
    }

    pub(super) fn intern_record(
        &mut self,
        name: &str,
        type_args: &[ConcreteType],
    ) -> Result<RecordId, CompileError> {
        let key = (name.to_string(), type_args.to_vec());
        if let Some(&id) = self.record_intern.get(&key) {
            return Ok(id);
        }
        let rec_def = &self.program.records[name];
        let rec_span = rec_def.span;
        let id = self.with_type_depth(name, rec_span, |this| {
            let rec_def = &this.program.records[name];
            let id = RecordId(this.records.len());
            this.records.push(LoweredRecord {
                id,
                name: sanitize_wat_ident(name),
                fields: Vec::new(),
                field_map: Vec::new(),
            });
            // Insert before lowering fields so recursive records terminate cleanly.
            this.record_intern.insert(key, id);

            let mut subst = HashMap::new();
            for (&tv, ct) in rec_def.type_params.iter().zip(type_args.iter()) {
                subst.insert(tv, ct.clone());
            }

            let mut fields = Vec::new();
            let mut field_map = Vec::with_capacity(rec_def.fields.len());
            for (_, fty) in &rec_def.fields {
                let fcty = this.concretize(fty, &subst, rec_def.span)?;
                if let Some(wty) = this.to_wasm_type(&fcty)? {
                    let fidx = fields.len();
                    fields.push(wty);
                    field_map.push(Some(fidx));
                } else {
                    field_map.push(None);
                }
            }
            this.records[id.0].fields = fields;
            this.records[id.0].field_map = field_map;
            Ok(id)
        })?;
        Ok(id)
    }

    pub(super) fn intern_adt(
        &mut self,
        name: &str,
        type_args: &[ConcreteType],
    ) -> Result<AdtId, CompileError> {
        let key = (name.to_string(), type_args.to_vec());
        if let Some(&id) = self.adt_intern.get(&key) {
            return Ok(id);
        }
        let adt_span = self.program.adts[name].span;
        let id = self.with_type_depth(name, adt_span, |this| {
            let adt_def = &this.program.adts[name];
            let id = AdtId(this.adts.len());
            this.adts.push(LoweredAdt {
                id,
                name: sanitize_wat_ident(name),
                variants: Vec::new(),
            });
            // Insert before lowering variants so recursive ADTs (`List`, `Tree`, etc.) terminate.
            this.adt_intern.insert(key, id);

            let mut subst = HashMap::new();
            for (&tv, ct) in adt_def.type_params.iter().zip(type_args.iter()) {
                subst.insert(tv, ct.clone());
            }

            let mut lowered_variants = Vec::with_capacity(adt_def.variants.len());
            for v in &adt_def.variants {
                let mut vfields = Vec::new();
                let mut field_map = Vec::with_capacity(v.fields.len());
                for fty in &v.fields {
                    let fcty = this.concretize(fty, &subst, v.span)?;
                    if let Some(wty) = this.to_wasm_type(&fcty)? {
                        let fidx = vfields.len();
                        vfields.push(wty);
                        field_map.push(Some(fidx));
                    } else {
                        field_map.push(None);
                    }
                }
                lowered_variants.push(LoweredVariant {
                    name: sanitize_wat_ident(&v.name),
                    fields: vfields,
                    field_map,
                });
            }
            this.adts[id.0].variants = lowered_variants;
            Ok(id)
        })?;
        Ok(id)
    }

    #[allow(clippy::wrong_self_convention)]
    pub(super) fn to_wasm_type(
        &mut self,
        ty: &ConcreteType,
    ) -> Result<Option<WasmValType>, CompileError> {
        match ty {
            ConcreteType::I32 | ConcreteType::Bool | ConcreteType::Char => {
                Ok(Some(WasmValType::I32))
            }
            ConcreteType::I64 => Ok(Some(WasmValType::I64)),
            ConcreteType::F32 => Ok(Some(WasmValType::F32)),
            ConcreteType::F64 => Ok(Some(WasmValType::F64)),
            ConcreteType::Unit => Ok(None),
            ConcreteType::Str => {
                self.uses_strings = true;
                Ok(Some(WasmValType::StrRef))
            }
            ConcreteType::Bytes => {
                self.uses_bytes = true;
                Ok(Some(WasmValType::BytesRef))
            }
            ConcreteType::BytesBuilder => {
                self.uses_bytes_builder = true;
                Ok(Some(WasmValType::BytesBuilderRef))
            }
            ConcreteType::Array(elem) => match self.intern_array_target(elem)? {
                ArrayTarget::Typed(aid) => Ok(Some(WasmValType::ArrayRef(aid))),
                ArrayTarget::Unit => Ok(Some(WasmValType::UnitArrayRef)),
            },
            ConcreteType::Func(params, ret) => {
                let sig = self.intern_closure_sig(params, ret)?;
                Ok(Some(WasmValType::ClosureRef(sig)))
            }
            ConcreteType::Tuple(elems) => {
                let tid = self.intern_tuple(elems)?;
                Ok(Some(WasmValType::TupleRef(tid)))
            }
            ConcreteType::Named(name, args) => {
                if self.program.records.contains_key(name) {
                    let rid = self.intern_record(name, args)?;
                    Ok(Some(WasmValType::RecordRef(rid)))
                } else {
                    let aid = self.intern_adt(name, args)?;
                    Ok(Some(WasmValType::AdtRef(aid)))
                }
            }
        }
    }

    pub(super) fn concretize(
        &self,
        ty: &Type,
        subst: &HashMap<TypeVarId, ConcreteType>,
        span: Span,
    ) -> Result<ConcreteType, CompileError> {
        match ty {
            Type::Prim(p) => Ok(ConcreteType::from_prim(*p)),
            Type::Func(params, ret) => {
                let mut cps = Vec::with_capacity(params.len());
                for p in params {
                    cps.push(self.concretize(p, subst, span)?);
                }
                let cr = self.concretize(ret, subst, span)?;
                Ok(ConcreteType::Func(cps, Box::new(cr)))
            }
            Type::Tuple(elems) => {
                let mut ces = Vec::with_capacity(elems.len());
                for e in elems {
                    ces.push(self.concretize(e, subst, span)?);
                }
                Ok(ConcreteType::Tuple(ces))
            }
            Type::Array(elem) => Ok(ConcreteType::Array(Box::new(
                self.concretize(elem, subst, span)?,
            ))),
            Type::Named(name, args) => {
                let mut cargs = Vec::with_capacity(args.len());
                for a in args {
                    cargs.push(self.concretize(a, subst, span)?);
                }
                Ok(ConcreteType::Named(name.clone(), cargs))
            }
            Type::Var(id) => {
                if let Some(ct) = subst.get(id) {
                    return Ok(ct.clone());
                }
                let constraint = self
                    .program
                    .var_constraints
                    .get(id)
                    .copied()
                    .unwrap_or(Constraint::Any);
                if let Some(prim) = constraint.default_prim() {
                    Ok(ConcreteType::from_prim(prim))
                } else {
                    Err(CompileError::new(
                        "lower",
                        format!(
                            "ambiguous type variable `'t{}` (constraint `{constraint}`); add a type annotation",
                            id.0
                        ),
                        span,
                    ))
                }
            }
        }
    }

    pub(super) fn concretize_vec(
        &self,
        tys: &[Type],
        subst: &HashMap<TypeVarId, ConcreteType>,
        span: Span,
    ) -> Result<Vec<ConcreteType>, CompileError> {
        let mut out = Vec::with_capacity(tys.len());
        for t in tys {
            out.push(self.concretize(t, subst, span)?);
        }
        Ok(out)
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(10)]
    fn verify_expansion_depth_bound_guard() {
        // Start from any reachable valid depth in 0..=MAX_TYPE_EXPANSION_DEPTH.
        let initial: usize = kani::any();
        kani::assume(initial <= MAX_TYPE_EXPANSION_DEPTH);

        let mut counter = TypeDepthCounter { depth: initial };
        let mut saved = [0usize; 4];
        let mut active = 0usize;

        let mut saw_ok = false;
        let mut saw_err = false;

        // Run up to 4 arbitrary enter/exit steps without overflow or bound violation.
        let mut step = 0u8;
        while step < 4 {
            if kani::any::<bool>() {
                let before = counter.depth();
                match counter.try_enter() {
                    Ok(prev) => {
                        saw_ok = true;
                        assert_eq!(prev, before);
                        assert!(before < MAX_TYPE_EXPANSION_DEPTH);
                        assert_eq!(counter.depth(), before + 1);
                        assert!(counter.depth() <= MAX_TYPE_EXPANSION_DEPTH);
                        saved[active] = prev;
                        active += 1;
                    }
                    Err(()) => {
                        saw_err = true;
                        assert_eq!(before, MAX_TYPE_EXPANSION_DEPTH);
                        assert_eq!(counter.depth(), MAX_TYPE_EXPANSION_DEPTH);
                    }
                }
            } else if active > 0 {
                let before = counter.depth();
                active -= 1;
                let prev = saved[active];
                counter.exit(prev);
                assert_eq!(counter.depth(), before - 1);
                assert_eq!(counter.depth(), prev);
            }
            step += 1;
        }

        // Unwind all remaining active frames and confirm exact restoration.
        while active > 0 {
            active -= 1;
            counter.exit(saved[active]);
        }
        assert_eq!(counter.depth(), initial);

        kani::cover!(saw_ok, "type depth enter succeeded below bound");
        kani::cover!(
            saw_err,
            "type depth enter rejected at MAX_TYPE_EXPANSION_DEPTH"
        );
    }
}
