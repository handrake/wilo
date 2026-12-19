mod closure;
mod monomorphize;
mod registry;

use std::collections::{HashMap, HashSet};

use crate::span::CompileError;
use crate::typecheck::{Builtin, TypedProgram};
use crate::types::ConcreteType;

pub const MAX_TYPE_EXPANSION_DEPTH: usize = 128;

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
    BytesRef,
    BytesBuilderRef,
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
                | WasmValType::BytesRef
                | WasmValType::BytesBuilderRef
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
    Clone(ArrayTarget),
    Init(ArrayTarget, SigId),
    Get(ArrayTarget),
    Set(ArrayTarget),
    SetInPlace(ArrayTarget),
    SwapInPlace(ArrayTarget),
    Slice(ArrayTarget),
    Concat(ArrayTarget),
    Push(ArrayTarget),
    Insert(ArrayTarget),
    Remove(ArrayTarget),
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
    pub uses_bytes: bool,
    pub uses_bytes_builder: bool,
    pub uses_hash_i64: bool,
    pub uses_hash_str: bool,
    pub uses_hash_bytes: bool,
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
        uses_bytes: lowerer.uses_bytes,
        uses_bytes_builder: lowerer.uses_bytes_builder,
        uses_hash_i64: lowerer.uses_hash_i64,
        uses_hash_str: lowerer.uses_hash_str,
        uses_hash_bytes: lowerer.uses_hash_bytes,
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
pub(super) enum ScopeBinding {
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

pub(super) struct FuncBuildCtx {
    pub(super) next_local: usize,
    pub(super) locals: Vec<(LocalId, WasmValType)>,
}

impl FuncBuildCtx {
    pub(super) fn new() -> Self {
        Self {
            next_local: 0,
            locals: Vec::new(),
        }
    }

    pub(super) fn alloc_param(&mut self) -> LocalId {
        let id = LocalId(self.next_local);
        self.next_local += 1;
        id
    }

    pub(super) fn alloc_local(&mut self, ty: WasmValType) -> LocalId {
        let id = LocalId(self.next_local);
        self.next_local += 1;
        self.locals.push((id, ty));
        id
    }
}

pub(super) struct Lowerer<'a> {
    pub(super) program: &'a TypedProgram,
    pub(super) closure_sigs: Vec<ClosureSig>,
    pub(super) sig_intern: HashMap<(Vec<WasmValType>, Option<WasmValType>), SigId>,
    pub(super) closure_subtypes: Vec<ClosureSubtype>,
    pub(super) uses_strings: bool,
    pub(super) uses_bytes: bool,
    pub(super) uses_bytes_builder: bool,
    pub(super) uses_hash_i64: bool,
    pub(super) uses_hash_str: bool,
    pub(super) uses_hash_bytes: bool,
    pub(super) uses_unit_array: bool,
    pub(super) string_literals: Vec<Vec<u8>>,
    pub(super) str_lit_intern: HashMap<Vec<u8>, StrLitId>,
    pub(super) arrays: Vec<LoweredArray>,
    pub(super) array_intern: HashMap<ConcreteType, ArrayId>,
    pub(super) array_helpers: Vec<ArrayHelper>,
    pub(super) array_helper_set: HashSet<ArrayHelper>,
    pub(super) tuples: Vec<LoweredTuple>,
    pub(super) tuple_intern: HashMap<Vec<ConcreteType>, TupleId>,
    pub(super) records: Vec<LoweredRecord>,
    pub(super) record_intern: HashMap<(String, Vec<ConcreteType>), RecordId>,
    pub(super) adts: Vec<LoweredAdt>,
    pub(super) adt_intern: HashMap<(String, Vec<ConcreteType>), AdtId>,
    pub(super) funcs: Vec<LoweredFunc>,
    pub(super) declared_funcs: Vec<FuncId>,
    pub(super) declared_set: HashSet<FuncId>,
    pub(super) mono_cache: HashMap<(String, Vec<ConcreteType>), FuncId>,
    pub(super) defn_wrapper_cache: HashMap<FuncId, (SubtypeId, FuncId)>,
    pub(super) builtin_wrapper_cache: HashMap<(Builtin, Vec<ConcreteType>), (SubtypeId, FuncId)>,
    pub(super) record_ctor_wrapper_cache: HashMap<RecordId, (SubtypeId, FuncId)>,
    pub(super) variant_ctor_wrapper_cache: HashMap<(AdtId, usize), (SubtypeId, FuncId)>,
    pub(super) lambda_counter: usize,
    pub(super) type_depth: usize,
}

impl<'a> Lowerer<'a> {
    pub(super) fn new(program: &'a TypedProgram) -> Self {
        Self {
            program,
            closure_sigs: Vec::new(),
            sig_intern: HashMap::new(),
            closure_subtypes: Vec::new(),
            uses_strings: false,
            uses_bytes: false,
            uses_bytes_builder: false,
            uses_hash_i64: false,
            uses_hash_str: false,
            uses_hash_bytes: false,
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
            type_depth: 0,
        }
    }

    pub(super) fn declare_func(&mut self, id: FuncId) {
        if self.declared_set.insert(id) {
            self.declared_funcs.push(id);
        }
    }

    pub(super) fn alloc_func_slot(&mut self, name: String) -> FuncId {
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
}

#[cfg(test)]
mod tests {
    use super::closure::collect_free_locals;
    use super::*;
    use crate::parser::parse;
    use crate::scope::ScopeSet;
    use crate::typecheck::TypedExprKind;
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

        let mut bound: ScopeSet<&str> = params.iter().map(|(n, _)| n.as_str()).collect();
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
