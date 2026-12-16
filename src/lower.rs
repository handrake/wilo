use std::collections::{HashMap, HashSet};

use crate::span::{CompileError, Span};
use crate::typecheck::{
    Builtin, TypedDefn, TypedExpr, TypedExprKind, TypedLetRecBinding, TypedPattern,
    TypedPatternKind, TypedProgram,
};
use crate::types::{ConcreteType, Constraint, Type, TypeVarId, sanitize_wat_ident};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SigId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubtypeId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TupleId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RecordId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AdtId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArrayId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StrLitId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FuncId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WasmValType {
    I32,
    I64,
    F32,
    F64,
    ClosureRef(SigId),
    TupleRef(TupleId),
    RecordRef(RecordId),
    AdtRef(AdtId),
    AdtVariantRef(AdtId, usize),
    StrRef,
    ArrayRef(ArrayId),
    UnitArrayRef,
}

impl WasmValType {
    pub fn is_gc_ref(self) -> bool {
        matches!(
            self,
            WasmValType::ClosureRef(_)
                | WasmValType::TupleRef(_)
                | WasmValType::RecordRef(_)
                | WasmValType::AdtRef(_)
                | WasmValType::AdtVariantRef(_, _)
                | WasmValType::StrRef
                | WasmValType::ArrayRef(_)
                | WasmValType::UnitArrayRef
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClosureCaptureField {
    pub ty: WasmValType,
    pub mutable_nullable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArrayTarget {
    Typed(ArrayId),
    Unit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArrayHelper {
    Make(ArrayTarget),
    Init(ArrayTarget, SigId),
    Get(ArrayTarget),
    Set(ArrayTarget),
    Slice(ArrayTarget),
    Concat(ArrayTarget),
    Push(ArrayTarget),
}

#[derive(Debug, Clone)]
pub struct LoweredArray {
    pub id: ArrayId,
    pub elem_wasm: WasmValType,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClosureSig {
    pub id: SigId,
    pub params: Vec<WasmValType>,
    pub ret: Option<WasmValType>,
}

#[derive(Debug, Clone)]
pub struct ClosureSubtype {
    pub id: SubtypeId,
    pub sig_id: SigId,
    pub fields: Vec<ClosureCaptureField>,
}

#[derive(Debug, Clone)]
pub struct LoweredTuple {
    pub id: TupleId,
    pub fields: Vec<WasmValType>,
    /// Maps Wilo tuple element index -> Wasm struct field index (`None` if `unit`).
    pub field_map: Vec<Option<usize>>,
}

#[derive(Debug, Clone)]
pub struct LoweredRecord {
    pub id: RecordId,
    pub name: String,
    pub fields: Vec<WasmValType>,
    /// Maps Wilo record field index -> Wasm struct field index (`None` if `unit`).
    pub field_map: Vec<Option<usize>>,
}

#[derive(Debug, Clone)]
pub struct LoweredVariant {
    pub name: String,
    pub fields: Vec<WasmValType>,
    /// Maps Wilo variant payload index -> Wasm struct field index (`None` if `unit`).
    pub field_map: Vec<Option<usize>>,
}

#[derive(Debug, Clone)]
pub struct LoweredAdt {
    pub id: AdtId,
    pub name: String,
    pub variants: Vec<LoweredVariant>,
}

#[derive(Debug, Clone)]
pub struct ClosureEnvInfo {
    pub env_local: LocalId,
    pub sig_id: SigId,
    pub subtype_id: SubtypeId,
}

#[derive(Debug, Clone)]
pub struct LoweredFunc {
    pub id: FuncId,
    pub name: String,
    pub env: Option<ClosureEnvInfo>,
    /// Non-unit user parameters (excluding `$env`).
    pub params: Vec<(LocalId, WasmValType)>,
    /// Local variables declared in the body (excluding params and `$env`).
    pub locals: Vec<(LocalId, WasmValType)>,
    pub ret: Option<WasmValType>,
    pub body: Vec<LoweredExpr>,
}

pub type LoweredSubPattern = (Option<usize>, Option<LocalId>, LoweredPattern);

#[derive(Debug, Clone)]
pub enum LoweredPattern {
    Wildcard,
    Bind(Option<LocalId>),
    I32Lit(i32),
    I64Lit(i64),
    F32Lit(f32),
    F64Lit(f64),
    StrLit(StrLitId),
    Tuple {
        tuple_id: TupleId,
        /// `(wasm_field_idx, temp_local_for_subpat, subpat)`
        fields: Vec<(Option<usize>, Option<LocalId>, LoweredPattern)>,
    },
    Record {
        record_id: RecordId,
        fields: Vec<(Option<usize>, Option<LocalId>, LoweredPattern)>,
    },
    Variant {
        adt_id: AdtId,
        variant_idx: usize,
        casted_local: Option<LocalId>,
        fields: Vec<(Option<usize>, Option<LocalId>, LoweredPattern)>,
    },
}

#[derive(Debug, Clone)]
pub struct LoweredMatchArm {
    pub pattern: LoweredPattern,
    pub body: Vec<LoweredExpr>,
}

#[derive(Debug, Clone)]
pub struct LoweredExpr {
    pub kind: LoweredExprKind,
    pub wasm_ty: Option<WasmValType>,
}

#[derive(Debug, Clone)]
pub enum LoweredExprKind {
    Unit,
    I32Const(i32),
    I64Const(i64),
    F32Const(f32),
    F64Const(f64),
    StrLit(StrLitId),
    NullRef(WasmValType),
    LocalGet(LocalId),
    LoadCapture {
        env_local: LocalId,
        subtype_id: SubtypeId,
        field_index: usize,
        nullable: bool,
    },
    MakeArray {
        target: ArrayTarget,
        args: Vec<LoweredExpr>,
    },
    ArrayLen {
        target: ArrayTarget,
        arg: Box<LoweredExpr>,
    },
    ArrayHelperCall {
        helper: ArrayHelper,
        args: Vec<LoweredExpr>,
    },
    MakeTuple {
        tuple_id: TupleId,
        args: Vec<LoweredExpr>,
    },
    TupleGet {
        target: Box<LoweredExpr>,
        tuple_id: TupleId,
        wasm_field_idx: Option<usize>,
    },
    MakeRecord {
        record_id: RecordId,
        args: Vec<LoweredExpr>,
    },
    RecordGet {
        target: Box<LoweredExpr>,
        record_id: RecordId,
        wasm_field_idx: Option<usize>,
    },
    MakeVariant {
        adt_id: AdtId,
        variant_idx: usize,
        args: Vec<LoweredExpr>,
    },
    Match {
        scrutinee: Box<LoweredExpr>,
        scrutinee_local: Option<LocalId>,
        arms: Vec<LoweredMatchArm>,
    },
    Let {
        bindings: Vec<(Option<LocalId>, LoweredExpr)>,
        body: Vec<LoweredExpr>,
    },
    LetRec {
        allocs: Vec<(LocalId, SubtypeId, FuncId, Vec<LoweredExpr>)>,
        backpatches: Vec<(LocalId, SubtypeId, usize, LocalId)>,
        body: Vec<LoweredExpr>,
    },
    If {
        cond: Box<LoweredExpr>,
        then_br: Box<LoweredExpr>,
        else_br: Box<LoweredExpr>,
    },
    Do(Vec<LoweredExpr>),
    BuiltinOp {
        builtin: Builtin,
        operand_ty: ConcreteType,
        args: Vec<LoweredExpr>,
    },
    CallDirect {
        func_id: FuncId,
        args: Vec<LoweredExpr>,
    },
    CallClosure {
        sig_id: SigId,
        callee: Box<LoweredExpr>,
        callee_local: LocalId,
        args: Vec<LoweredExpr>,
    },
    MakeClosure {
        subtype_id: SubtypeId,
        func_id: FuncId,
        captures: Vec<LoweredExpr>,
    },
}

#[derive(Debug, Clone)]
pub struct LoweredModule {
    pub closure_sigs: Vec<ClosureSig>,
    pub closure_subtypes: Vec<ClosureSubtype>,
    pub uses_strings: bool,
    pub uses_unit_array: bool,
    pub string_literals: Vec<Vec<u8>>,
    pub arrays: Vec<LoweredArray>,
    pub array_helpers: Vec<ArrayHelper>,
    pub tuples: Vec<LoweredTuple>,
    pub records: Vec<LoweredRecord>,
    pub adts: Vec<LoweredAdt>,
    pub funcs: Vec<LoweredFunc>,
    pub declared_funcs: Vec<FuncId>,
    pub main_func: FuncId,
}

pub fn lower(program: &TypedProgram) -> Result<LoweredModule, CompileError> {
    let mut lowerer = Lowerer::new(program);
    let main_func = lowerer.monomorphize_defn("main", &[], program.defns["main"].span)?;
    Ok(LoweredModule {
        closure_sigs: lowerer.closure_sigs,
        closure_subtypes: lowerer.closure_subtypes,
        uses_strings: lowerer.uses_strings,
        uses_unit_array: lowerer.uses_unit_array,
        string_literals: lowerer.string_literals,
        arrays: lowerer.arrays,
        array_helpers: lowerer.array_helpers,
        tuples: lowerer.tuples,
        records: lowerer.records,
        adts: lowerer.adts,
        funcs: lowerer.funcs,
        declared_funcs: lowerer.declared_funcs,
        main_func,
    })
}

#[derive(Clone)]
enum ScopeBinding {
    Unit,
    Local(LocalId, ConcreteType),
    SelfEnv(LocalId, ConcreteType),
    Capture {
        index: usize,
        ty: ConcreteType,
        env_local: LocalId,
        subtype_id: SubtypeId,
        nullable: bool,
    },
}

struct FuncBuildCtx {
    next_local: usize,
    locals: Vec<(LocalId, WasmValType)>,
}

impl FuncBuildCtx {
    fn new() -> Self {
        Self {
            next_local: 0,
            locals: Vec::new(),
        }
    }

    fn alloc_param(&mut self) -> LocalId {
        let id = LocalId(self.next_local);
        self.next_local += 1;
        id
    }

    fn alloc_local(&mut self, ty: WasmValType) -> LocalId {
        let id = LocalId(self.next_local);
        self.next_local += 1;
        self.locals.push((id, ty));
        id
    }
}

struct Lowerer<'a> {
    program: &'a TypedProgram,
    closure_sigs: Vec<ClosureSig>,
    sig_intern: HashMap<(Vec<WasmValType>, Option<WasmValType>), SigId>,
    closure_subtypes: Vec<ClosureSubtype>,
    uses_strings: bool,
    uses_unit_array: bool,
    string_literals: Vec<Vec<u8>>,
    str_lit_intern: HashMap<Vec<u8>, StrLitId>,
    arrays: Vec<LoweredArray>,
    array_intern: HashMap<ConcreteType, ArrayId>,
    array_helpers: Vec<ArrayHelper>,
    array_helper_set: HashSet<ArrayHelper>,
    tuples: Vec<LoweredTuple>,
    tuple_intern: HashMap<Vec<ConcreteType>, TupleId>,
    records: Vec<LoweredRecord>,
    record_intern: HashMap<(String, Vec<ConcreteType>), RecordId>,
    adts: Vec<LoweredAdt>,
    adt_intern: HashMap<(String, Vec<ConcreteType>), AdtId>,
    funcs: Vec<LoweredFunc>,
    declared_funcs: Vec<FuncId>,
    declared_set: HashSet<FuncId>,
    mono_cache: HashMap<(String, Vec<ConcreteType>), FuncId>,
    defn_wrapper_cache: HashMap<FuncId, (SubtypeId, FuncId)>,
    builtin_wrapper_cache: HashMap<(Builtin, Vec<ConcreteType>), (SubtypeId, FuncId)>,
    record_ctor_wrapper_cache: HashMap<RecordId, (SubtypeId, FuncId)>,
    variant_ctor_wrapper_cache: HashMap<(AdtId, usize), (SubtypeId, FuncId)>,
    lambda_counter: usize,
}

impl<'a> Lowerer<'a> {
    fn new(program: &'a TypedProgram) -> Self {
        Self {
            program,
            closure_sigs: Vec::new(),
            sig_intern: HashMap::new(),
            closure_subtypes: Vec::new(),
            uses_strings: false,
            uses_unit_array: false,
            string_literals: Vec::new(),
            str_lit_intern: HashMap::new(),
            arrays: Vec::new(),
            array_intern: HashMap::new(),
            array_helpers: Vec::new(),
            array_helper_set: HashSet::new(),
            tuples: Vec::new(),
            tuple_intern: HashMap::new(),
            records: Vec::new(),
            record_intern: HashMap::new(),
            adts: Vec::new(),
            adt_intern: HashMap::new(),
            funcs: Vec::new(),
            declared_funcs: Vec::new(),
            declared_set: HashSet::new(),
            mono_cache: HashMap::new(),
            defn_wrapper_cache: HashMap::new(),
            builtin_wrapper_cache: HashMap::new(),
            record_ctor_wrapper_cache: HashMap::new(),
            variant_ctor_wrapper_cache: HashMap::new(),
            lambda_counter: 0,
        }
    }

    fn declare_func(&mut self, id: FuncId) {
        if self.declared_set.insert(id) {
            self.declared_funcs.push(id);
        }
    }

    fn alloc_func_slot(&mut self, name: String) -> FuncId {
        let id = FuncId(self.funcs.len());
        self.funcs.push(LoweredFunc {
            id,
            name,
            env: None,
            params: Vec::new(),
            locals: Vec::new(),
            ret: None,
            body: Vec::new(),
        });
        id
    }

    fn intern_closure_sig(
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

    fn alloc_subtype(&mut self, sig_id: SigId, fields: Vec<ClosureCaptureField>) -> SubtypeId {
        let id = SubtypeId(self.closure_subtypes.len());
        self.closure_subtypes
            .push(ClosureSubtype { id, sig_id, fields });
        id
    }

    fn intern_str_lit(&mut self, s: &str) -> StrLitId {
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

    fn intern_array_target(&mut self, elem: &ConcreteType) -> Result<ArrayTarget, CompileError> {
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
        let id = ArrayId(self.arrays.len());
        self.arrays.push(LoweredArray { id, elem_wasm });
        self.array_intern.insert(elem.clone(), id);
        Ok(ArrayTarget::Typed(id))
    }

    fn register_array_helper(&mut self, helper: ArrayHelper) {
        if self.array_helper_set.insert(helper) {
            self.array_helpers.push(helper);
        }
    }

    fn intern_tuple(&mut self, elems: &[ConcreteType]) -> Result<TupleId, CompileError> {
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

    fn intern_record(
        &mut self,
        name: &str,
        type_args: &[ConcreteType],
    ) -> Result<RecordId, CompileError> {
        let key = (name.to_string(), type_args.to_vec());
        if let Some(&id) = self.record_intern.get(&key) {
            return Ok(id);
        }
        let rec_def = &self.program.records[name];
        let id = RecordId(self.records.len());
        self.records.push(LoweredRecord {
            id,
            name: sanitize_wat_ident(name),
            fields: Vec::new(),
            field_map: Vec::new(),
        });
        // Insert before lowering fields so recursive records terminate cleanly.
        self.record_intern.insert(key, id);

        let mut subst = HashMap::new();
        for (&tv, ct) in rec_def.type_params.iter().zip(type_args.iter()) {
            subst.insert(tv, ct.clone());
        }

        let mut fields = Vec::new();
        let mut field_map = Vec::with_capacity(rec_def.fields.len());
        for (_, fty) in &rec_def.fields {
            let fcty = self.concretize(fty, &subst, rec_def.span)?;
            if let Some(wty) = self.to_wasm_type(&fcty)? {
                let fidx = fields.len();
                fields.push(wty);
                field_map.push(Some(fidx));
            } else {
                field_map.push(None);
            }
        }
        self.records[id.0].fields = fields;
        self.records[id.0].field_map = field_map;
        Ok(id)
    }

    fn intern_adt(
        &mut self,
        name: &str,
        type_args: &[ConcreteType],
    ) -> Result<AdtId, CompileError> {
        let key = (name.to_string(), type_args.to_vec());
        if let Some(&id) = self.adt_intern.get(&key) {
            return Ok(id);
        }
        let adt_def = &self.program.adts[name];
        let id = AdtId(self.adts.len());
        self.adts.push(LoweredAdt {
            id,
            name: sanitize_wat_ident(name),
            variants: Vec::new(),
        });
        // Insert before lowering variants so recursive ADTs (`List`, `Tree`, etc.) terminate.
        self.adt_intern.insert(key, id);

        let mut subst = HashMap::new();
        for (&tv, ct) in adt_def.type_params.iter().zip(type_args.iter()) {
            subst.insert(tv, ct.clone());
        }

        let mut lowered_variants = Vec::with_capacity(adt_def.variants.len());
        for v in &adt_def.variants {
            let mut vfields = Vec::new();
            let mut field_map = Vec::with_capacity(v.fields.len());
            for fty in &v.fields {
                let fcty = self.concretize(fty, &subst, v.span)?;
                if let Some(wty) = self.to_wasm_type(&fcty)? {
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
        self.adts[id.0].variants = lowered_variants;
        Ok(id)
    }

    #[allow(clippy::wrong_self_convention)]
    fn to_wasm_type(&mut self, ty: &ConcreteType) -> Result<Option<WasmValType>, CompileError> {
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

    fn concretize(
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

    fn monomorphize_defn(
        &mut self,
        name: &str,
        type_args: &[ConcreteType],
        call_span: Span,
    ) -> Result<FuncId, CompileError> {
        let key = (name.to_string(), type_args.to_vec());
        if let Some(&id) = self.mono_cache.get(&key) {
            return Ok(id);
        }

        let defn: &TypedDefn = &self.program.defns[name];
        if defn.scheme.quantified.len() != type_args.len() {
            return Err(CompileError::new(
                "lower",
                format!(
                    "internal error: wrong number of type arguments for `{name}` (expected {}, got {})",
                    defn.scheme.quantified.len(),
                    type_args.len()
                ),
                call_span,
            ));
        }

        let mut subst = HashMap::new();
        for ((var_id, _), ct) in defn.scheme.quantified.iter().zip(type_args.iter()) {
            subst.insert(*var_id, ct.clone());
        }

        let mangled = if type_args.is_empty() {
            sanitize_wat_ident(name)
        } else {
            let suffix: Vec<String> = type_args.iter().map(|t| t.mangle()).collect();
            format!("{}__{}", sanitize_wat_ident(name), suffix.join("__"))
        };

        let func_id = self.alloc_func_slot(mangled);
        self.mono_cache.insert(key, func_id);

        let mut ctx = FuncBuildCtx::new();
        let mut scope = HashMap::new();
        let mut wasm_params = Vec::new();

        for (pname, pty) in &defn.params {
            let cty = self.concretize(pty, &subst, defn.span)?;
            if let Some(wty) = self.to_wasm_type(&cty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                scope.insert(pname.clone(), ScopeBinding::Local(lid, cty));
            } else {
                scope.insert(pname.clone(), ScopeBinding::Unit);
            }
        }

        let ret_cty = self.concretize(&defn.ret_ty, &subst, defn.span)?;
        let wasm_ret = self.to_wasm_type(&ret_cty)?;

        let mut lowered_body = Vec::with_capacity(defn.body.len());
        for expr in &defn.body {
            lowered_body.push(self.lower_expr(expr, &subst, &scope, &mut ctx)?);
        }

        let func = &mut self.funcs[func_id.0];
        func.params = wasm_params;
        func.locals = ctx.locals;
        func.ret = wasm_ret;
        func.body = lowered_body;

        Ok(func_id)
    }

    fn lower_expr(
        &mut self,
        expr: &TypedExpr,
        subst: &HashMap<TypeVarId, ConcreteType>,
        scope: &HashMap<String, ScopeBinding>,
        ctx: &mut FuncBuildCtx,
    ) -> Result<LoweredExpr, CompileError> {
        let cty = self.concretize(&expr.ty, subst, expr.span)?;
        let wasm_ty = self.to_wasm_type(&cty)?;

        match &expr.kind {
            TypedExprKind::IntLit(v) => match cty {
                ConcreteType::I32 => {
                    let val = i32::try_from(*v).map_err(|_| {
                        CompileError::new(
                            "lower",
                            format!("integer literal `{v}` out of range for `i32`"),
                            expr.span,
                        )
                    })?;
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::I32Const(val),
                        wasm_ty,
                    })
                }
                ConcreteType::I64 => {
                    let val = i64::try_from(*v).map_err(|_| {
                        CompileError::new(
                            "lower",
                            format!("integer literal `{v}` out of range for `i64`"),
                            expr.span,
                        )
                    })?;
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::I64Const(val),
                        wasm_ty,
                    })
                }
                _ => Err(CompileError::new(
                    "lower",
                    format!("internal error: integer literal with non-integer type `{cty}`"),
                    expr.span,
                )),
            },
            TypedExprKind::FloatLit(v) => match cty {
                ConcreteType::F32 => Ok(LoweredExpr {
                    kind: LoweredExprKind::F32Const(*v as f32),
                    wasm_ty,
                }),
                ConcreteType::F64 => Ok(LoweredExpr {
                    kind: LoweredExprKind::F64Const(*v),
                    wasm_ty,
                }),
                _ => Err(CompileError::new(
                    "lower",
                    format!("internal error: float literal with non-float type `{cty}`"),
                    expr.span,
                )),
            },
            TypedExprKind::BoolLit(b) => Ok(LoweredExpr {
                kind: LoweredExprKind::I32Const(if *b { 1 } else { 0 }),
                wasm_ty,
            }),
            TypedExprKind::CharLit(c) => Ok(LoweredExpr {
                kind: LoweredExprKind::I32Const(*c as u32 as i32),
                wasm_ty,
            }),
            TypedExprKind::StrLit(s) => {
                let id = self.intern_str_lit(s);
                Ok(LoweredExpr {
                    kind: LoweredExprKind::StrLit(id),
                    wasm_ty,
                })
            }
            TypedExprKind::NilLit => Ok(LoweredExpr {
                kind: LoweredExprKind::Unit,
                wasm_ty: None,
            }),
            TypedExprKind::LocalVar(name) => match &scope[name] {
                ScopeBinding::Unit => Ok(LoweredExpr {
                    kind: LoweredExprKind::Unit,
                    wasm_ty: None,
                }),
                ScopeBinding::Local(lid, _) | ScopeBinding::SelfEnv(lid, _) => Ok(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(*lid),
                    wasm_ty,
                }),
                ScopeBinding::Capture {
                    index,
                    env_local,
                    subtype_id,
                    nullable,
                    ..
                } => Ok(LoweredExpr {
                    kind: LoweredExprKind::LoadCapture {
                        env_local: *env_local,
                        subtype_id: *subtype_id,
                        field_index: *index + 1,
                        nullable: *nullable,
                    },
                    wasm_ty,
                }),
            },
            TypedExprKind::DefnRef { name, type_args } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let target_func = self.monomorphize_defn(name, &concrete_args, expr.span)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("defn ref must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_defn_wrapper(target_func, param_tys, ret_ty)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeClosure {
                        subtype_id,
                        func_id: wrapper_func,
                        captures: vec![],
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::BuiltinRef { builtin, type_args } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("builtin ref must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_builtin_wrapper(*builtin, &concrete_args, param_tys, ret_ty)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeClosure {
                        subtype_id,
                        func_id: wrapper_func,
                        captures: vec![],
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::RecordCtorRef {
                record_name,
                type_args,
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let record_id = self.intern_record(record_name, &concrete_args)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("record ctor must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_record_ctor_wrapper(record_id, param_tys, ret_ty)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeClosure {
                        subtype_id,
                        func_id: wrapper_func,
                        captures: vec![],
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::VariantCtorRef {
                adt_name,
                variant_idx,
                type_args,
                ..
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let adt_id = self.intern_adt(adt_name, &concrete_args)?;
                let ConcreteType::Func(param_tys, ret_ty) = &cty else {
                    unreachable!("variant ctor must have function type");
                };
                let (subtype_id, wrapper_func) =
                    self.get_or_make_variant_ctor_wrapper(adt_id, *variant_idx, param_tys, ret_ty)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeClosure {
                        subtype_id,
                        func_id: wrapper_func,
                        captures: vec![],
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Tuple(elems) => {
                let Some(WasmValType::TupleRef(tuple_id)) = wasm_ty else {
                    unreachable!("tuple must have TupleRef wasm type");
                };
                let mut largs = Vec::with_capacity(elems.len());
                for e in elems {
                    largs.push(self.lower_expr(e, subst, scope, ctx)?);
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeTuple {
                        tuple_id,
                        args: largs,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Array(elems) => {
                let target = match wasm_ty {
                    Some(WasmValType::ArrayRef(aid)) => ArrayTarget::Typed(aid),
                    Some(WasmValType::UnitArrayRef) => ArrayTarget::Unit,
                    _ => unreachable!("array expression must have ArrayRef or UnitArrayRef type"),
                };
                let mut largs = Vec::with_capacity(elems.len());
                for e in elems {
                    largs.push(self.lower_expr(e, subst, scope, ctx)?);
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::MakeArray {
                        target,
                        args: largs,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::TupleGet { target, index } => {
                let ltarget = self.lower_expr(target, subst, scope, ctx)?;
                let Some(WasmValType::TupleRef(tuple_id)) = ltarget.wasm_ty else {
                    unreachable!("TupleGet target must be TupleRef");
                };
                let wasm_field_idx = self.tuples[tuple_id.0].field_map[*index];
                Ok(LoweredExpr {
                    kind: LoweredExprKind::TupleGet {
                        target: Box::new(ltarget),
                        tuple_id,
                        wasm_field_idx,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::RecordGet {
                target,
                record_name,
                type_args,
                field_index,
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, expr.span)?;
                let record_id = self.intern_record(record_name, &concrete_args)?;
                let ltarget = self.lower_expr(target, subst, scope, ctx)?;
                let wasm_field_idx = self.records[record_id.0].field_map[*field_index];
                Ok(LoweredExpr {
                    kind: LoweredExprKind::RecordGet {
                        target: Box::new(ltarget),
                        record_id,
                        wasm_field_idx,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Match { scrutinee, arms } => {
                let lscrut = self.lower_expr(scrutinee, subst, scope, ctx)?;
                let scrutinee_local = lscrut.wasm_ty.map(|w| ctx.alloc_local(w));
                let mut lowered_arms = Vec::with_capacity(arms.len());
                for arm in arms {
                    let mut arm_scope = scope.clone();
                    let lpat = self.lower_pattern(&arm.pattern, subst, &mut arm_scope, ctx)?;
                    let mut lbody = Vec::with_capacity(arm.body.len());
                    for e in &arm.body {
                        lbody.push(self.lower_expr(e, subst, &arm_scope, ctx)?);
                    }
                    lowered_arms.push(LoweredMatchArm {
                        pattern: lpat,
                        body: lbody,
                    });
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::Match {
                        scrutinee: Box::new(lscrut),
                        scrutinee_local,
                        arms: lowered_arms,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Let { bindings, body } => {
                let mut inner_scope = scope.clone();
                let mut lowered_bindings = Vec::with_capacity(bindings.len());
                for (bname, bty, binit) in bindings {
                    let bcty = self.concretize(bty, subst, binit.span)?;
                    let lowered_init = self.lower_expr(binit, subst, &inner_scope, ctx)?;
                    if let Some(bwty) = self.to_wasm_type(&bcty)? {
                        let lid = ctx.alloc_local(bwty);
                        inner_scope.insert(bname.clone(), ScopeBinding::Local(lid, bcty));
                        lowered_bindings.push((Some(lid), lowered_init));
                    } else {
                        inner_scope.insert(bname.clone(), ScopeBinding::Unit);
                        lowered_bindings.push((None, lowered_init));
                    }
                }
                let mut lowered_body = Vec::with_capacity(body.len());
                for e in body {
                    lowered_body.push(self.lower_expr(e, subst, &inner_scope, ctx)?);
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::Let {
                        bindings: lowered_bindings,
                        body: lowered_body,
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::LetRec { bindings, body } => {
                self.lower_letrec(bindings, body, subst, scope, ctx, wasm_ty)
            }
            TypedExprKind::Fn {
                params,
                ret_ty,
                body,
            } => self.lower_lambda(params, ret_ty, body, expr.span, subst, scope, wasm_ty),
            TypedExprKind::If {
                cond,
                then_br,
                else_br,
            } => {
                let lcond = self.lower_expr(cond, subst, scope, ctx)?;
                let lthen = self.lower_expr(then_br, subst, scope, ctx)?;
                let lelse = self.lower_expr(else_br, subst, scope, ctx)?;
                Ok(LoweredExpr {
                    kind: LoweredExprKind::If {
                        cond: Box::new(lcond),
                        then_br: Box::new(lthen),
                        else_br: Box::new(lelse),
                    },
                    wasm_ty,
                })
            }
            TypedExprKind::Do(exprs) => {
                let mut lowered = Vec::with_capacity(exprs.len());
                for e in exprs {
                    lowered.push(self.lower_expr(e, subst, scope, ctx)?);
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::Do(lowered),
                    wasm_ty,
                })
            }
            TypedExprKind::Call { callee, args } => match &callee.kind {
                TypedExprKind::DefnRef { name, type_args } => {
                    let concrete_args = self.concretize_vec(type_args, subst, callee.span)?;
                    let func_id = self.monomorphize_defn(name, &concrete_args, callee.span)?;
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::CallDirect {
                            func_id,
                            args: largs,
                        },
                        wasm_ty,
                    })
                }
                TypedExprKind::BuiltinRef { builtin, type_args } => {
                    let concrete_args = self.concretize_vec(type_args, subst, callee.span)?;
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    self.lower_builtin_call(*builtin, &concrete_args, largs, wasm_ty)
                }
                TypedExprKind::RecordCtorRef {
                    record_name,
                    type_args,
                } => {
                    let concrete_args = self.concretize_vec(type_args, subst, callee.span)?;
                    let record_id = self.intern_record(record_name, &concrete_args)?;
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::MakeRecord {
                            record_id,
                            args: largs,
                        },
                        wasm_ty,
                    })
                }
                TypedExprKind::VariantCtorRef {
                    adt_name,
                    variant_idx,
                    type_args,
                    ..
                } => {
                    let concrete_args = self.concretize_vec(type_args, subst, callee.span)?;
                    let adt_id = self.intern_adt(adt_name, &concrete_args)?;
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::MakeVariant {
                            adt_id,
                            variant_idx: *variant_idx,
                            args: largs,
                        },
                        wasm_ty,
                    })
                }
                _ => {
                    let lcallee = self.lower_expr(callee, subst, scope, ctx)?;
                    let Some(WasmValType::ClosureRef(sig_id)) = lcallee.wasm_ty else {
                        return Err(CompileError::new(
                            "lower",
                            "internal error: indirect callee is not a closure",
                            callee.span,
                        ));
                    };
                    let callee_local = ctx.alloc_local(WasmValType::ClosureRef(sig_id));
                    let mut largs = Vec::with_capacity(args.len());
                    for a in args {
                        largs.push(self.lower_expr(a, subst, scope, ctx)?);
                    }
                    Ok(LoweredExpr {
                        kind: LoweredExprKind::CallClosure {
                            sig_id,
                            callee: Box::new(lcallee),
                            callee_local,
                            args: largs,
                        },
                        wasm_ty,
                    })
                }
            },
        }
    }

    fn lower_pattern(
        &mut self,
        pat: &TypedPattern,
        subst: &HashMap<TypeVarId, ConcreteType>,
        scope: &mut HashMap<String, ScopeBinding>,
        ctx: &mut FuncBuildCtx,
    ) -> Result<LoweredPattern, CompileError> {
        let cty = self.concretize(&pat.ty, subst, pat.span)?;
        match &pat.kind {
            TypedPatternKind::Wildcard | TypedPatternKind::NilLit => Ok(LoweredPattern::Wildcard),
            TypedPatternKind::Var(name) => {
                if let Some(wty) = self.to_wasm_type(&cty)? {
                    let lid = ctx.alloc_local(wty);
                    scope.insert(name.clone(), ScopeBinding::Local(lid, cty));
                    Ok(LoweredPattern::Bind(Some(lid)))
                } else {
                    scope.insert(name.clone(), ScopeBinding::Unit);
                    Ok(LoweredPattern::Bind(None))
                }
            }
            TypedPatternKind::IntLit(v) => match cty {
                ConcreteType::I32 => {
                    let val = i32::try_from(*v).map_err(|_| {
                        CompileError::new(
                            "lower",
                            format!("integer pattern `{v}` out of range for `i32`"),
                            pat.span,
                        )
                    })?;
                    Ok(LoweredPattern::I32Lit(val))
                }
                ConcreteType::I64 => {
                    let val = i64::try_from(*v).map_err(|_| {
                        CompileError::new(
                            "lower",
                            format!("integer pattern `{v}` out of range for `i64`"),
                            pat.span,
                        )
                    })?;
                    Ok(LoweredPattern::I64Lit(val))
                }
                _ => Err(CompileError::new(
                    "lower",
                    format!("internal error: integer pattern with non-integer type `{cty}`"),
                    pat.span,
                )),
            },
            TypedPatternKind::FloatLit(v) => match cty {
                ConcreteType::F32 => Ok(LoweredPattern::F32Lit(*v as f32)),
                ConcreteType::F64 => Ok(LoweredPattern::F64Lit(*v)),
                _ => Err(CompileError::new(
                    "lower",
                    format!("internal error: float pattern with non-float type `{cty}`"),
                    pat.span,
                )),
            },
            TypedPatternKind::BoolLit(b) => Ok(LoweredPattern::I32Lit(if *b { 1 } else { 0 })),
            TypedPatternKind::CharLit(c) => Ok(LoweredPattern::I32Lit(*c as u32 as i32)),
            TypedPatternKind::StrLit(s) => {
                let id = self.intern_str_lit(s);
                Ok(LoweredPattern::StrLit(id))
            }
            TypedPatternKind::Tuple(subpats) => {
                let Some(WasmValType::TupleRef(tuple_id)) = self.to_wasm_type(&cty)? else {
                    unreachable!("tuple pattern must have TupleRef type");
                };
                let field_map = self.tuples[tuple_id.0].field_map.clone();
                let wasm_fields = self.tuples[tuple_id.0].fields.clone();
                let fields =
                    self.lower_subpatterns(subpats, &field_map, &wasm_fields, subst, scope, ctx)?;
                Ok(LoweredPattern::Tuple { tuple_id, fields })
            }
            TypedPatternKind::Record {
                record_name,
                type_args,
                args,
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, pat.span)?;
                let record_id = self.intern_record(record_name, &concrete_args)?;
                let field_map = self.records[record_id.0].field_map.clone();
                let wasm_fields = self.records[record_id.0].fields.clone();
                let fields =
                    self.lower_subpatterns(args, &field_map, &wasm_fields, subst, scope, ctx)?;
                Ok(LoweredPattern::Record { record_id, fields })
            }
            TypedPatternKind::Variant {
                adt_name,
                variant_idx,
                type_args,
                args,
            } => {
                let concrete_args = self.concretize_vec(type_args, subst, pat.span)?;
                let adt_id = self.intern_adt(adt_name, &concrete_args)?;
                let field_map = self.adts[adt_id.0].variants[*variant_idx].field_map.clone();
                let wasm_fields = self.adts[adt_id.0].variants[*variant_idx].fields.clone();
                let fields =
                    self.lower_subpatterns(args, &field_map, &wasm_fields, subst, scope, ctx)?;
                let needs_casted = fields
                    .iter()
                    .any(|(wf, _, sp)| wf.is_some() && !matches!(sp, LoweredPattern::Wildcard));
                let casted_local = if needs_casted {
                    Some(ctx.alloc_local(WasmValType::AdtVariantRef(adt_id, *variant_idx)))
                } else {
                    None
                };
                Ok(LoweredPattern::Variant {
                    adt_id,
                    variant_idx: *variant_idx,
                    casted_local,
                    fields,
                })
            }
        }
    }

    fn lower_subpatterns(
        &mut self,
        subpats: &[TypedPattern],
        field_map: &[Option<usize>],
        wasm_fields: &[WasmValType],
        subst: &HashMap<TypeVarId, ConcreteType>,
        scope: &mut HashMap<String, ScopeBinding>,
        ctx: &mut FuncBuildCtx,
    ) -> Result<Vec<LoweredSubPattern>, CompileError> {
        let mut out = Vec::with_capacity(subpats.len());
        for (idx, sp) in subpats.iter().enumerate() {
            let wf = field_map[idx];
            let lowered_sp = self.lower_pattern(sp, subst, scope, ctx)?;
            let sub_local = match (wf, &lowered_sp) {
                (Some(widx), pat) if !matches!(pat, LoweredPattern::Wildcard) => {
                    Some(ctx.alloc_local(wasm_fields[widx]))
                }
                _ => None,
            };
            out.push((wf, sub_local, lowered_sp));
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_lambda(
        &mut self,
        params: &[(String, Type)],
        ret_ty: &Type,
        body: &[TypedExpr],
        span: Span,
        subst: &HashMap<TypeVarId, ConcreteType>,
        outer_scope: &HashMap<String, ScopeBinding>,
        wasm_ty: Option<WasmValType>,
    ) -> Result<LoweredExpr, CompileError> {
        let mut param_ctys = Vec::with_capacity(params.len());
        for (_, pty) in params {
            param_ctys.push(self.concretize(pty, subst, span)?);
        }
        let ret_cty = self.concretize(ret_ty, subst, span)?;
        let sig_id = self.intern_closure_sig(&param_ctys, &ret_cty)?;

        let mut bound: HashSet<String> = params.iter().map(|(n, _)| n.clone()).collect();
        let mut free_vars = Vec::new();
        for e in body {
            collect_free_locals(e, &mut bound, &mut free_vars);
        }

        let mut cap_exprs = Vec::new();
        let mut cap_wasm_fields = Vec::new();
        let mut inner_captures: Vec<(String, Option<(usize, ConcreteType)>)> = Vec::new();

        for fv in free_vars {
            match &outer_scope[&fv] {
                ScopeBinding::Unit => {
                    inner_captures.push((fv, None));
                }
                ScopeBinding::Local(lid, cty) | ScopeBinding::SelfEnv(lid, cty) => {
                    let wty = self.to_wasm_type(cty)?.unwrap();
                    let idx = cap_wasm_fields.len();
                    cap_wasm_fields.push(ClosureCaptureField {
                        ty: wty,
                        mutable_nullable: false,
                    });
                    cap_exprs.push(LoweredExpr {
                        kind: LoweredExprKind::LocalGet(*lid),
                        wasm_ty: Some(wty),
                    });
                    inner_captures.push((fv, Some((idx, cty.clone()))));
                }
                ScopeBinding::Capture {
                    index,
                    ty,
                    env_local,
                    subtype_id,
                    nullable,
                } => {
                    let wty = self.to_wasm_type(ty)?.unwrap();
                    let idx = cap_wasm_fields.len();
                    cap_wasm_fields.push(ClosureCaptureField {
                        ty: wty,
                        mutable_nullable: false,
                    });
                    cap_exprs.push(LoweredExpr {
                        kind: LoweredExprKind::LoadCapture {
                            env_local: *env_local,
                            subtype_id: *subtype_id,
                            field_index: *index + 1,
                            nullable: *nullable,
                        },
                        wasm_ty: Some(wty),
                    });
                    inner_captures.push((fv, Some((idx, ty.clone()))));
                }
            }
        }

        let subtype_id = self.alloc_subtype(sig_id, cap_wasm_fields);
        let lam_idx = self.lambda_counter;
        self.lambda_counter += 1;
        let func_id = self.alloc_func_slot(format!("lam_{lam_idx}"));
        self.declare_func(func_id);

        let mut inner_ctx = FuncBuildCtx::new();
        let env_local = inner_ctx.alloc_param();

        let mut inner_scope = HashMap::new();
        for (name, cap_opt) in inner_captures {
            match cap_opt {
                None => {
                    inner_scope.insert(name, ScopeBinding::Unit);
                }
                Some((idx, cty)) => {
                    inner_scope.insert(
                        name,
                        ScopeBinding::Capture {
                            index: idx,
                            ty: cty,
                            env_local,
                            subtype_id,
                            nullable: false,
                        },
                    );
                }
            }
        }

        let mut wasm_params = Vec::new();
        for ((pname, _), cty) in params.iter().zip(param_ctys) {
            if let Some(wty) = self.to_wasm_type(&cty)? {
                let lid = inner_ctx.alloc_param();
                wasm_params.push((lid, wty));
                inner_scope.insert(pname.clone(), ScopeBinding::Local(lid, cty));
            } else {
                inner_scope.insert(pname.clone(), ScopeBinding::Unit);
            }
        }

        let wasm_ret = self.to_wasm_type(&ret_cty)?;
        let mut lowered_body = Vec::with_capacity(body.len());
        for e in body {
            lowered_body.push(self.lower_expr(e, subst, &inner_scope, &mut inner_ctx)?);
        }

        let func = &mut self.funcs[func_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.locals = inner_ctx.locals;
        func.ret = wasm_ret;
        func.body = lowered_body;

        Ok(LoweredExpr {
            kind: LoweredExprKind::MakeClosure {
                subtype_id,
                func_id,
                captures: cap_exprs,
            },
            wasm_ty,
        })
    }

    fn lower_letrec(
        &mut self,
        bindings: &[TypedLetRecBinding],
        body: &[TypedExpr],
        subst: &HashMap<TypeVarId, ConcreteType>,
        outer_scope: &HashMap<String, ScopeBinding>,
        ctx: &mut FuncBuildCtx,
        wasm_ty: Option<WasmValType>,
    ) -> Result<LoweredExpr, CompileError> {
        struct PendingRec {
            name: String,
            fn_cty: ConcreteType,
            param_ctys: Vec<ConcreteType>,
            ret_cty: ConcreteType,
            sig_id: SigId,
            local_id: LocalId,
            func_id: FuncId,
        }

        let mut pending = Vec::with_capacity(bindings.len());
        let mut letrec_map: HashMap<String, usize> = HashMap::new();

        // Pass 1: concretize signatures, allocate outer locals and lifted function slots
        for (idx, b) in bindings.iter().enumerate() {
            let fn_cty = self.concretize(&b.fn_ty, subst, b.span)?;
            let mut param_ctys = Vec::with_capacity(b.params.len());
            for (_, pty) in &b.params {
                param_ctys.push(self.concretize(pty, subst, b.span)?);
            }
            let ret_cty = self.concretize(&b.ret_ty, subst, b.span)?;
            let sig_id = self.intern_closure_sig(&param_ctys, &ret_cty)?;
            let local_id = ctx.alloc_local(WasmValType::ClosureRef(sig_id));
            let lam_idx = self.lambda_counter;
            self.lambda_counter += 1;
            let func_id = self.alloc_func_slot(format!("lam_{lam_idx}"));
            self.declare_func(func_id);

            letrec_map.insert(b.name.clone(), idx);
            pending.push(PendingRec {
                name: b.name.clone(),
                fn_cty,
                param_ctys,
                ret_cty,
                sig_id,
                local_id,
                func_id,
            });
        }

        // Pass 2: build each closure subtype, lift bodies, and collect backpatches
        let mut allocs = Vec::with_capacity(bindings.len());
        let mut backpatches = Vec::new();

        for (idx, b) in bindings.iter().enumerate() {
            let sig_id = pending[idx].sig_id;
            let local_id = pending[idx].local_id;
            let func_id = pending[idx].func_id;
            let fn_cty = pending[idx].fn_cty.clone();
            let param_ctys = pending[idx].param_ctys.clone();
            let ret_cty = pending[idx].ret_cty.clone();

            let mut bound: HashSet<String> = b.params.iter().map(|(n, _)| n.clone()).collect();
            let mut free_vars = Vec::new();
            for e in &b.body {
                collect_free_locals(e, &mut bound, &mut free_vars);
            }

            let mut cap_exprs = Vec::new();
            let mut cap_fields = Vec::new();
            type LetRecCapture = (String, Option<(usize, ConcreteType, bool)>);
            let mut inner_captures: Vec<LetRecCapture> = Vec::new();
            let bp_start = backpatches.len();

            for fv in free_vars {
                if fv == b.name {
                    // Self-reference uses `$env` directly (no capture field needed).
                    continue;
                }
                if let Some(&sib_idx) = letrec_map.get(&fv) {
                    let sib_sig = pending[sib_idx].sig_id;
                    let sib_cty = pending[sib_idx].fn_cty.clone();
                    let sib_local = pending[sib_idx].local_id;
                    let wty = WasmValType::ClosureRef(sib_sig);
                    let cap_idx = cap_fields.len();
                    cap_fields.push(ClosureCaptureField {
                        ty: wty,
                        mutable_nullable: true,
                    });
                    cap_exprs.push(LoweredExpr {
                        kind: LoweredExprKind::NullRef(wty),
                        wasm_ty: Some(wty),
                    });
                    inner_captures.push((fv, Some((cap_idx, sib_cty, true))));
                    backpatches.push((local_id, SubtypeId(0), cap_idx, sib_local));
                } else {
                    match &outer_scope[&fv] {
                        ScopeBinding::Unit => {
                            inner_captures.push((fv, None));
                        }
                        ScopeBinding::Local(lid, cty) | ScopeBinding::SelfEnv(lid, cty) => {
                            let wty = self.to_wasm_type(cty)?.unwrap();
                            let cap_idx = cap_fields.len();
                            cap_fields.push(ClosureCaptureField {
                                ty: wty,
                                mutable_nullable: false,
                            });
                            cap_exprs.push(LoweredExpr {
                                kind: LoweredExprKind::LocalGet(*lid),
                                wasm_ty: Some(wty),
                            });
                            inner_captures.push((fv, Some((cap_idx, cty.clone(), false))));
                        }
                        ScopeBinding::Capture {
                            index,
                            ty,
                            env_local,
                            subtype_id,
                            nullable,
                        } => {
                            let wty = self.to_wasm_type(ty)?.unwrap();
                            let cap_idx = cap_fields.len();
                            cap_fields.push(ClosureCaptureField {
                                ty: wty,
                                mutable_nullable: false,
                            });
                            cap_exprs.push(LoweredExpr {
                                kind: LoweredExprKind::LoadCapture {
                                    env_local: *env_local,
                                    subtype_id: *subtype_id,
                                    field_index: *index + 1,
                                    nullable: *nullable,
                                },
                                wasm_ty: Some(wty),
                            });
                            inner_captures.push((fv, Some((cap_idx, ty.clone(), false))));
                        }
                    }
                }
            }

            let subtype_id = self.alloc_subtype(sig_id, cap_fields);
            for bp in &mut backpatches[bp_start..] {
                bp.1 = subtype_id;
            }

            let mut inner_ctx = FuncBuildCtx::new();
            let env_local = inner_ctx.alloc_param();

            let mut inner_scope = HashMap::new();
            inner_scope.insert(b.name.clone(), ScopeBinding::SelfEnv(env_local, fn_cty));
            for (name, cap_opt) in inner_captures {
                match cap_opt {
                    None => {
                        inner_scope.insert(name, ScopeBinding::Unit);
                    }
                    Some((cap_idx, cty, nullable)) => {
                        inner_scope.insert(
                            name,
                            ScopeBinding::Capture {
                                index: cap_idx,
                                ty: cty,
                                env_local,
                                subtype_id,
                                nullable,
                            },
                        );
                    }
                }
            }

            let mut wasm_params = Vec::new();
            for ((pname, _), cty) in b.params.iter().zip(param_ctys.into_iter()) {
                if let Some(wty) = self.to_wasm_type(&cty)? {
                    let lid = inner_ctx.alloc_param();
                    wasm_params.push((lid, wty));
                    inner_scope.insert(pname.clone(), ScopeBinding::Local(lid, cty));
                } else {
                    inner_scope.insert(pname.clone(), ScopeBinding::Unit);
                }
            }

            let wasm_ret = self.to_wasm_type(&ret_cty)?;
            let mut lowered_body = Vec::with_capacity(b.body.len());
            for e in &b.body {
                lowered_body.push(self.lower_expr(e, subst, &inner_scope, &mut inner_ctx)?);
            }

            let func = &mut self.funcs[func_id.0];
            func.env = Some(ClosureEnvInfo {
                env_local,
                sig_id,
                subtype_id,
            });
            func.params = wasm_params;
            func.locals = inner_ctx.locals;
            func.ret = wasm_ret;
            func.body = lowered_body;

            allocs.push((local_id, subtype_id, func_id, cap_exprs));
        }

        // Pass 3: lower the `letrec` body with all bindings in scope
        let mut body_scope = outer_scope.clone();
        for p in pending {
            body_scope.insert(p.name, ScopeBinding::Local(p.local_id, p.fn_cty));
        }
        let mut lowered_body = Vec::with_capacity(body.len());
        for e in body {
            lowered_body.push(self.lower_expr(e, subst, &body_scope, ctx)?);
        }

        Ok(LoweredExpr {
            kind: LoweredExprKind::LetRec {
                allocs,
                backpatches,
                body: lowered_body,
            },
            wasm_ty,
        })
    }

    fn lower_builtin_call(
        &mut self,
        builtin: Builtin,
        concrete_args: &[ConcreteType],
        args: Vec<LoweredExpr>,
        wasm_ty: Option<WasmValType>,
    ) -> Result<LoweredExpr, CompileError> {
        match builtin {
            Builtin::ArrayLen => {
                let target = self.intern_array_target(&concrete_args[0])?;
                let arg = args.into_iter().next().unwrap();
                Ok(LoweredExpr {
                    kind: LoweredExprKind::ArrayLen {
                        target,
                        arg: Box::new(arg),
                    },
                    wasm_ty,
                })
            }
            Builtin::ArrayMake
            | Builtin::ArrayInit
            | Builtin::ArrayGet
            | Builtin::ArraySet
            | Builtin::ArraySlice
            | Builtin::ArrayConcat
            | Builtin::ArrayPush => {
                let elem_cty = &concrete_args[0];
                let target = self.intern_array_target(elem_cty)?;
                let helper = match builtin {
                    Builtin::ArrayMake => ArrayHelper::Make(target),
                    Builtin::ArrayInit => {
                        let sig_id = self.intern_closure_sig(&[ConcreteType::I64], elem_cty)?;
                        ArrayHelper::Init(target, sig_id)
                    }
                    Builtin::ArrayGet => ArrayHelper::Get(target),
                    Builtin::ArraySet => ArrayHelper::Set(target),
                    Builtin::ArraySlice => ArrayHelper::Slice(target),
                    Builtin::ArrayConcat => ArrayHelper::Concat(target),
                    Builtin::ArrayPush => ArrayHelper::Push(target),
                    _ => unreachable!(),
                };
                self.register_array_helper(helper);
                Ok(LoweredExpr {
                    kind: LoweredExprKind::ArrayHelperCall { helper, args },
                    wasm_ty,
                })
            }
            _ => {
                let operand_ty = concrete_args.first().cloned().unwrap_or(ConcreteType::Unit);
                if matches!(
                    builtin,
                    Builtin::StrLen
                        | Builtin::StrByteAt
                        | Builtin::StrConcat
                        | Builtin::StrSlice
                        | Builtin::PrintStr
                        | Builtin::Println
                ) || operand_ty == ConcreteType::Str
                {
                    self.uses_strings = true;
                }
                Ok(LoweredExpr {
                    kind: LoweredExprKind::BuiltinOp {
                        builtin,
                        operand_ty,
                        args,
                    },
                    wasm_ty,
                })
            }
        }
    }

    fn get_or_make_defn_wrapper(
        &mut self,
        target_func: FuncId,
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> Result<(SubtypeId, FuncId), CompileError> {
        if let Some(&cached) = self.defn_wrapper_cache.get(&target_func) {
            return Ok(cached);
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty)?;
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let target_name = self.funcs[target_func.0].name.clone();
        let wrapper_id = self.alloc_func_slot(format!("wrap_{target_name}"));
        self.declare_func(wrapper_id);

        let mut ctx = FuncBuildCtx::new();
        let env_local = ctx.alloc_param();
        let mut wasm_params = Vec::new();
        let mut call_args = Vec::new();

        for pty in param_tys {
            if let Some(wty) = self.to_wasm_type(pty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                call_args.push(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(lid),
                    wasm_ty: Some(wty),
                });
            }
        }
        let wasm_ret = self.to_wasm_type(ret_ty)?;
        let body = vec![LoweredExpr {
            kind: LoweredExprKind::CallDirect {
                func_id: target_func,
                args: call_args,
            },
            wasm_ty: wasm_ret,
        }];

        let func = &mut self.funcs[wrapper_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.ret = wasm_ret;
        func.body = body;

        self.defn_wrapper_cache
            .insert(target_func, (subtype_id, wrapper_id));
        Ok((subtype_id, wrapper_id))
    }

    fn get_or_make_builtin_wrapper(
        &mut self,
        builtin: Builtin,
        concrete_args: &[ConcreteType],
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> Result<(SubtypeId, FuncId), CompileError> {
        let key = (builtin, concrete_args.to_vec());
        if let Some(&cached) = self.builtin_wrapper_cache.get(&key) {
            return Ok(cached);
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty)?;
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let suffix: Vec<String> = concrete_args.iter().map(|t| t.mangle()).collect();
        let name = if suffix.is_empty() {
            format!("wrap_builtin_{}", sanitize_wat_ident(builtin.name()))
        } else {
            format!(
                "wrap_builtin_{}__{}",
                sanitize_wat_ident(builtin.name()),
                suffix.join("__")
            )
        };
        let wrapper_id = self.alloc_func_slot(name);
        self.declare_func(wrapper_id);

        let mut ctx = FuncBuildCtx::new();
        let env_local = ctx.alloc_param();
        let mut wasm_params = Vec::new();
        let mut op_args = Vec::new();
        for pty in param_tys {
            if let Some(wty) = self.to_wasm_type(pty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                op_args.push(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(lid),
                    wasm_ty: Some(wty),
                });
            } else {
                op_args.push(LoweredExpr {
                    kind: LoweredExprKind::Unit,
                    wasm_ty: None,
                });
            }
        }
        let wasm_ret = self.to_wasm_type(ret_ty)?;
        let body = vec![self.lower_builtin_call(builtin, concrete_args, op_args, wasm_ret)?];

        let func = &mut self.funcs[wrapper_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.ret = wasm_ret;
        func.body = body;

        self.builtin_wrapper_cache
            .insert(key, (subtype_id, wrapper_id));
        Ok((subtype_id, wrapper_id))
    }

    fn get_or_make_record_ctor_wrapper(
        &mut self,
        record_id: RecordId,
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> Result<(SubtypeId, FuncId), CompileError> {
        if let Some(&cached) = self.record_ctor_wrapper_cache.get(&record_id) {
            return Ok(cached);
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty)?;
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let rec_name = self.records[record_id.0].name.clone();
        let wrapper_id = self.alloc_func_slot(format!("wrap_rec_{rec_name}_{}", record_id.0));
        self.declare_func(wrapper_id);

        let mut ctx = FuncBuildCtx::new();
        let env_local = ctx.alloc_param();
        let mut wasm_params = Vec::new();
        let mut ctor_args = Vec::new();
        for pty in param_tys {
            if let Some(wty) = self.to_wasm_type(pty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                ctor_args.push(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(lid),
                    wasm_ty: Some(wty),
                });
            }
        }
        let wasm_ret = self.to_wasm_type(ret_ty)?;
        let body = vec![LoweredExpr {
            kind: LoweredExprKind::MakeRecord {
                record_id,
                args: ctor_args,
            },
            wasm_ty: wasm_ret,
        }];

        let func = &mut self.funcs[wrapper_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.ret = wasm_ret;
        func.body = body;

        self.record_ctor_wrapper_cache
            .insert(record_id, (subtype_id, wrapper_id));
        Ok((subtype_id, wrapper_id))
    }

    fn get_or_make_variant_ctor_wrapper(
        &mut self,
        adt_id: AdtId,
        variant_idx: usize,
        param_tys: &[ConcreteType],
        ret_ty: &ConcreteType,
    ) -> Result<(SubtypeId, FuncId), CompileError> {
        let key = (adt_id, variant_idx);
        if let Some(&cached) = self.variant_ctor_wrapper_cache.get(&key) {
            return Ok(cached);
        }
        let sig_id = self.intern_closure_sig(param_tys, ret_ty)?;
        let subtype_id = self.alloc_subtype(sig_id, vec![]);
        let vname = self.adts[adt_id.0].variants[variant_idx].name.clone();
        let wrapper_id = self.alloc_func_slot(format!("wrap_var_{vname}_{}", adt_id.0));
        self.declare_func(wrapper_id);

        let mut ctx = FuncBuildCtx::new();
        let env_local = ctx.alloc_param();
        let mut wasm_params = Vec::new();
        let mut ctor_args = Vec::new();
        for pty in param_tys {
            if let Some(wty) = self.to_wasm_type(pty)? {
                let lid = ctx.alloc_param();
                wasm_params.push((lid, wty));
                ctor_args.push(LoweredExpr {
                    kind: LoweredExprKind::LocalGet(lid),
                    wasm_ty: Some(wty),
                });
            }
        }
        let wasm_ret = self.to_wasm_type(ret_ty)?;
        let body = vec![LoweredExpr {
            kind: LoweredExprKind::MakeVariant {
                adt_id,
                variant_idx,
                args: ctor_args,
            },
            wasm_ty: wasm_ret,
        }];

        let func = &mut self.funcs[wrapper_id.0];
        func.env = Some(ClosureEnvInfo {
            env_local,
            sig_id,
            subtype_id,
        });
        func.params = wasm_params;
        func.ret = wasm_ret;
        func.body = body;

        self.variant_ctor_wrapper_cache
            .insert(key, (subtype_id, wrapper_id));
        Ok((subtype_id, wrapper_id))
    }

    fn concretize_vec(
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

fn collect_typed_pattern_binders(pat: &TypedPattern, bound: &mut HashSet<String>) {
    match &pat.kind {
        TypedPatternKind::Var(name) => {
            bound.insert(name.clone());
        }
        TypedPatternKind::Tuple(subs)
        | TypedPatternKind::Record { args: subs, .. }
        | TypedPatternKind::Variant { args: subs, .. } => {
            for p in subs {
                collect_typed_pattern_binders(p, bound);
            }
        }
        TypedPatternKind::Wildcard
        | TypedPatternKind::IntLit(_)
        | TypedPatternKind::FloatLit(_)
        | TypedPatternKind::BoolLit(_)
        | TypedPatternKind::CharLit(_)
        | TypedPatternKind::StrLit(_)
        | TypedPatternKind::NilLit => {}
    }
}

fn collect_free_locals(expr: &TypedExpr, bound: &mut HashSet<String>, out: &mut Vec<String>) {
    match &expr.kind {
        TypedExprKind::IntLit(_)
        | TypedExprKind::FloatLit(_)
        | TypedExprKind::BoolLit(_)
        | TypedExprKind::CharLit(_)
        | TypedExprKind::StrLit(_)
        | TypedExprKind::NilLit
        | TypedExprKind::DefnRef { .. }
        | TypedExprKind::BuiltinRef { .. }
        | TypedExprKind::RecordCtorRef { .. }
        | TypedExprKind::VariantCtorRef { .. } => {}
        TypedExprKind::LocalVar(name) => {
            if !bound.contains(name) && !out.contains(name) {
                out.push(name.clone());
            }
        }
        TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) => {
            for e in elems {
                collect_free_locals(e, bound, out);
            }
        }
        TypedExprKind::TupleGet { target, .. } | TypedExprKind::RecordGet { target, .. } => {
            collect_free_locals(target, bound, out);
        }
        TypedExprKind::Match { scrutinee, arms } => {
            collect_free_locals(scrutinee, bound, out);
            for arm in arms {
                let mut arm_bound = bound.clone();
                collect_typed_pattern_binders(&arm.pattern, &mut arm_bound);
                for e in &arm.body {
                    collect_free_locals(e, &mut arm_bound, out);
                }
            }
        }
        TypedExprKind::Let { bindings, body } => {
            let mut inner_bound = bound.clone();
            for (bname, _, binit) in bindings {
                collect_free_locals(binit, &mut inner_bound, out);
                inner_bound.insert(bname.clone());
            }
            for e in body {
                collect_free_locals(e, &mut inner_bound, out);
            }
        }
        TypedExprKind::LetRec { bindings, body } => {
            let mut inner_bound = bound.clone();
            for b in bindings {
                inner_bound.insert(b.name.clone());
            }
            for b in bindings {
                let mut fn_bound = inner_bound.clone();
                for (pname, _) in &b.params {
                    fn_bound.insert(pname.clone());
                }
                for e in &b.body {
                    collect_free_locals(e, &mut fn_bound, out);
                }
            }
            for e in body {
                collect_free_locals(e, &mut inner_bound, out);
            }
        }
        TypedExprKind::Fn { params, body, .. } => {
            let mut inner_bound = bound.clone();
            for (pname, _) in params {
                inner_bound.insert(pname.clone());
            }
            for e in body {
                collect_free_locals(e, &mut inner_bound, out);
            }
        }
        TypedExprKind::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_free_locals(cond, bound, out);
            collect_free_locals(then_br, bound, out);
            collect_free_locals(else_br, bound, out);
        }
        TypedExprKind::Do(exprs) => {
            for e in exprs {
                collect_free_locals(e, bound, out);
            }
        }
        TypedExprKind::Call { callee, args } => {
            collect_free_locals(callee, bound, out);
            for a in args {
                collect_free_locals(a, bound, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;
    use crate::typecheck::typecheck;

    fn lower_src(src: &str) -> Result<LoweredModule, CompileError> {
        let prog = parse(src).expect("parse");
        let typed = typecheck(&prog).expect("typecheck");
        lower(&typed)
    }

    #[test]
    fn collect_free_locals_respects_let_shadowing_and_match_binders() {
        let prog = parse(
            r#"
            (deftype Option [a] (None) (Some a))
            (defn main []
              (let [outer 10
                    shadowed 20
                    opt (Some 30)
                    f (fn [p]
                        (let [shadowed 99]
                          (match opt
                            [(Some bound) (+ (+ outer shadowed) (+ p bound))]
                            [(None) outer])))]
                (let [_ (f 1)] nil)))
            "#,
        )
        .expect("parse");
        let typed = typecheck(&prog).expect("typecheck");

        // Locate the `fn` expression inside `main`'s `let` bindings
        let TypedExprKind::Let { bindings, .. } = &typed.defns["main"].body[0].kind else {
            panic!("expected let");
        };
        let TypedExprKind::Fn { params, body, .. } = &bindings[3].2.kind else {
            panic!("expected fn");
        };

        let mut bound: HashSet<String> = params.iter().map(|(n, _)| n.clone()).collect();
        let mut free = Vec::new();
        for e in body {
            collect_free_locals(e, &mut bound, &mut free);
        }

        // `opt` and `outer` are free; `p`, `shadowed`, and `bound` must NOT be captured
        assert_eq!(free, vec!["opt".to_string(), "outer".to_string()]);
    }

    #[test]
    fn unit_captures_and_struct_fields_are_elided() {
        let module = lower_src(
            r#"
            (defrecord Rec [^unit u ^i64 n ^unit u2])
            (deftype Opt [a] (None) (Some a))
            (defn main []
              (let [u nil
                    x 42
                    f (fn [a] (if (= a u) x 0))
                    r (Rec nil (f nil) nil)
                    t (tuple nil (get r n) nil)
                    o (Some nil)]
                (match o
                  [(Some nil) (let [_ (get t 0)] nil)]
                  [(None) nil])))
            "#,
        )
        .expect("lower");

        // Lambda captures `u` (unit -> elided) and `x` (i64 -> 1 field)
        assert_eq!(module.closure_subtypes.len(), 1);
        assert_eq!(
            module.closure_subtypes[0].fields,
            vec![ClosureCaptureField {
                ty: WasmValType::I64,
                mutable_nullable: false,
            }]
        );

        // Record has 3 Wilo fields, only 1 non-unit Wasm field
        assert_eq!(module.records.len(), 1);
        assert_eq!(module.records[0].fields, vec![WasmValType::I64]);
        assert_eq!(module.records[0].field_map, vec![None, Some(0), None]);

        // Tuple has 3 Wilo elements, only 1 non-unit Wasm field
        assert_eq!(module.tuples.len(), 1);
        assert_eq!(module.tuples[0].fields, vec![WasmValType::I64]);
        assert_eq!(module.tuples[0].field_map, vec![None, Some(0), None]);

        // (Opt unit): `Some` variant has 0 Wasm fields
        assert_eq!(module.adts.len(), 1);
        assert!(module.adts[0].variants[1].fields.is_empty());
        assert_eq!(module.adts[0].variants[1].field_map, vec![None]);
    }

    #[test]
    fn integer_min_max_range_checks() {
        let ok = lower_src(
            r#"
            (defn main []
              (let [a -2147483648i32
                    b 2147483647i32
                    c -9223372036854775808
                    d 9223372036854775807]
                nil))
            "#,
        );
        assert!(ok.is_ok(), "exact i32/i64 min/max must lower cleanly");

        let err = lower_src("(defn main [] (let [x 9223372036854775808] nil))").unwrap_err();
        assert_eq!(err.stage, "lower");
        assert!(err.message.contains("out of range for `i64`"));
    }
}
