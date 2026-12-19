use std::collections::{HashMap, HashSet};

use crate::ast::{DefSpec, Defn, Expr, FieldAccess, FloatWidth, IntWidth, PrimType, Program};
use crate::scope::ScopeMap;
use crate::span::{CompileError, Span, Spanned};
use crate::types::{Constraint, Scheme, Type, TypeVarId};

use super::scc::{compute_callable_sccs, tarjan_sccs};
use super::{
    Builtin, CtorKind, EnvEntry, TypeChecker, TypedAdtDef, TypedContract, TypedDefSpec, TypedDefn,
    TypedEnsuresClause, TypedExpr, TypedExprKind, TypedInvariantClause, TypedLetRecBinding,
    TypedMatchArm, TypedPattern, TypedProgram, TypedRecordDef, TypedVariantDef, VarState,
    collect_free_vars, instantiate_scheme, subst_type,
};

impl TypeChecker {
    fn register_types(&mut self, program: &Program) -> Result<(), CompileError> {
        let reserved_types = [
            "i32",
            "i64",
            "f32",
            "f64",
            "bool",
            "char",
            "unit",
            "str",
            "bytes",
            "bytes-builder",
            "int",
            "fn",
            "tuple",
            "array",
        ];

        // Pass 1: register all nominal type names and their arities so mutually
        // recursive records/ADTs can reference one another.
        for rec in &program.records {
            if reserved_types.contains(&rec.name.as_str()) {
                return Err(CompileError::new(
                    "type",
                    format!("cannot redefine built-in type `{}`", rec.name),
                    rec.span,
                ));
            }
            if self
                .type_arities
                .insert(rec.name.clone(), rec.type_params.len())
                .is_some()
            {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate type definition `{}`", rec.name),
                    rec.span,
                ));
            }
        }
        for adt in &program.adts {
            if reserved_types.contains(&adt.name.as_str()) {
                return Err(CompileError::new(
                    "type",
                    format!("cannot redefine built-in type `{}`", adt.name),
                    adt.span,
                ));
            }
            if self
                .type_arities
                .insert(adt.name.clone(), adt.type_params.len())
                .is_some()
            {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate type definition `{}`", adt.name),
                    adt.span,
                ));
            }
        }

        // Pass 2: lower record field types and register record constructors.
        for rec in &program.records {
            if Builtin::from_name(&rec.name).is_some() {
                return Err(CompileError::new(
                    "type",
                    format!("record constructor `{}` collides with built-in", rec.name),
                    rec.span,
                ));
            }
            let (tp_ids, tp_map) = self.alloc_type_params(&rec.type_params, &rec.name)?;
            let mut seen_fields = HashSet::new();
            let mut fields = Vec::with_capacity(rec.fields.len());
            let mut field_tys = Vec::with_capacity(rec.fields.len());
            for f in &rec.fields {
                if !seen_fields.insert(f.name.clone()) {
                    return Err(CompileError::new(
                        "type",
                        format!("duplicate field `{}` in `defrecord {}`", f.name, rec.name),
                        f.span,
                    ));
                }
                let ty = self.lower_type_expr(&f.ty, &tp_map)?;
                field_tys.push(ty.clone());
                fields.push((f.name.clone(), ty));
            }

            let ret_ty = Type::Named(
                rec.name.clone(),
                tp_ids.iter().map(|&id| Type::Var(id)).collect(),
            );
            let scheme = Scheme {
                quantified: tp_ids.iter().map(|&id| (id, Constraint::Any)).collect(),
                ty: Type::Func(field_tys, Box::new(ret_ty)),
            };
            let ctor_kind = CtorKind::Record {
                record_name: rec.name.clone(),
            };
            if self
                .ctors
                .insert(rec.name.clone(), (ctor_kind.clone(), scheme.clone()))
                .is_some()
            {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate constructor `{}`", rec.name),
                    rec.span,
                ));
            }
            self.global_env.insert(
                rec.name.clone(),
                EnvEntry::Ctor {
                    kind: ctor_kind,
                    scheme,
                },
            );
            self.records.insert(
                rec.name.clone(),
                TypedRecordDef {
                    name: rec.name.clone(),
                    type_params: tp_ids,
                    fields,
                    ghost_fields: rec.fields.iter().map(|f| f.is_ghost).collect(),
                    invariants: Vec::new(),
                    span: rec.span,
                },
            );
        }

        // Pass 3: lower ADT variant types and register variant constructors.
        for adt in &program.adts {
            let (tp_ids, tp_map) = self.alloc_type_params(&adt.type_params, &adt.name)?;
            let ret_ty = Type::Named(
                adt.name.clone(),
                tp_ids.iter().map(|&id| Type::Var(id)).collect(),
            );
            let mut typed_variants = Vec::with_capacity(adt.variants.len());
            for (v_idx, v) in adt.variants.iter().enumerate() {
                if Builtin::from_name(&v.name).is_some() {
                    return Err(CompileError::new(
                        "type",
                        format!("variant constructor `{}` collides with built-in", v.name),
                        v.span,
                    ));
                }
                let mut vfield_tys = Vec::with_capacity(v.fields.len());
                for fte in &v.fields {
                    vfield_tys.push(self.lower_type_expr(fte, &tp_map)?);
                }
                let scheme = Scheme {
                    quantified: tp_ids.iter().map(|&id| (id, Constraint::Any)).collect(),
                    ty: Type::Func(vfield_tys.clone(), Box::new(ret_ty.clone())),
                };
                let ctor_kind = CtorKind::Variant {
                    adt_name: adt.name.clone(),
                    variant_idx: v_idx,
                    variant_name: v.name.clone(),
                };
                if self
                    .ctors
                    .insert(v.name.clone(), (ctor_kind.clone(), scheme.clone()))
                    .is_some()
                {
                    return Err(CompileError::new(
                        "type",
                        format!("duplicate constructor `{}`", v.name),
                        v.span,
                    ));
                }
                self.global_env.insert(
                    v.name.clone(),
                    EnvEntry::Ctor {
                        kind: ctor_kind,
                        scheme,
                    },
                );
                typed_variants.push(TypedVariantDef {
                    name: v.name.clone(),
                    fields: vfield_tys,
                    ghost_fields: v.ghost_fields.clone(),
                    invariant: None,
                    span: v.span,
                });
            }
            self.adts.insert(
                adt.name.clone(),
                TypedAdtDef {
                    name: adt.name.clone(),
                    type_params: tp_ids,
                    variants: typed_variants,
                    invariants: Vec::new(),
                    span: adt.span,
                },
            );
        }

        // Pass 4: reject non-regular recursive types whose type arguments grow across
        // a cycle (direct or mutual), which would otherwise diverge during monomorphization.
        self.check_recursive_types(program)?;

        Ok(())
    }

    fn check_recursive_types(&self, program: &Program) -> Result<(), CompileError> {
        let mut order = Vec::with_capacity(program.records.len() + program.adts.len());
        let mut deps: HashMap<String, Vec<String>> = HashMap::new();
        for rec in &program.records {
            order.push(rec.name.clone());
            let mut refs = Vec::new();
            for (_, fty) in &self.records[&rec.name].fields {
                collect_named_type_refs(fty, &mut refs);
            }
            deps.insert(rec.name.clone(), refs);
        }
        for adt in &program.adts {
            order.push(adt.name.clone());
            let mut refs = Vec::new();
            for v in &self.adts[&adt.name].variants {
                for fty in &v.fields {
                    collect_named_type_refs(fty, &mut refs);
                }
            }
            deps.insert(adt.name.clone(), refs);
        }

        let sccs = tarjan_sccs(&order, &deps);
        let mut scc_of: HashMap<&str, usize> = HashMap::with_capacity(order.len());
        for (idx, scc) in sccs.iter().enumerate() {
            for name in scc {
                scc_of.insert(name.as_str(), idx);
            }
        }

        for rec in &program.records {
            let caller_scc = scc_of[rec.name.as_str()];
            let typed = &self.records[&rec.name];
            for (ast_f, (_, fty)) in rec.fields.iter().zip(&typed.fields) {
                check_non_growing_recursive_args(&rec.name, caller_scc, fty, &scc_of, ast_f.span)?;
            }
        }
        for adt in &program.adts {
            let caller_scc = scc_of[adt.name.as_str()];
            let typed = &self.adts[&adt.name];
            for (ast_v, tv) in adt.variants.iter().zip(&typed.variants) {
                for fty in &tv.fields {
                    check_non_growing_recursive_args(
                        &adt.name, caller_scc, fty, &scc_of, ast_v.span,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn alloc_type_params(
        &mut self,
        params: &[(String, Span)],
        owner: &str,
    ) -> Result<(Vec<TypeVarId>, HashMap<String, TypeVarId>), CompileError> {
        let mut ids = Vec::with_capacity(params.len());
        let mut map = HashMap::new();
        for (name, span) in params {
            let id = self.fresh_var(Constraint::Any);
            if map.insert(name.clone(), id).is_some() {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate type parameter `{name}` in `{owner}`"),
                    *span,
                ));
            }
            ids.push(id);
        }
        Ok((ids, map))
    }

    pub(super) fn check_program(
        &mut self,
        program: &Program,
    ) -> Result<TypedProgram, CompileError> {
        self.register_types(program)?;

        let mut defn_map: HashMap<String, &Defn> = HashMap::new();
        let mut spec_map: HashMap<String, &DefSpec> = HashMap::new();
        let mut defn_order = Vec::new();
        let mut spec_order = Vec::new();
        let mut all_order = Vec::new();

        for defn in &program.defns {
            if Builtin::from_name(&defn.name).is_some() {
                return Err(CompileError::new(
                    "type",
                    format!("cannot redefine built-in `{}`", defn.name),
                    defn.span,
                ));
            }
            if self.ctors.contains_key(&defn.name) {
                return Err(CompileError::new(
                    "type",
                    format!("`defn {}` collides with data constructor", defn.name),
                    defn.span,
                ));
            }
            if defn_map.insert(defn.name.clone(), defn).is_some() {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate top-level definition `{}`", defn.name),
                    defn.span,
                ));
            }
            defn_order.push(defn.name.clone());
            all_order.push(defn.name.clone());
        }

        for spec in &program.specs {
            if Builtin::from_name(&spec.name).is_some() {
                return Err(CompileError::new(
                    "type",
                    format!("cannot redefine built-in `{}`", spec.name),
                    spec.span,
                ));
            }
            if self.ctors.contains_key(&spec.name) {
                return Err(CompileError::new(
                    "type",
                    format!("`defspec {}` collides with data constructor", spec.name),
                    spec.span,
                ));
            }
            if defn_map.contains_key(&spec.name)
                || spec_map.insert(spec.name.clone(), spec).is_some()
            {
                return Err(CompileError::new(
                    "type",
                    format!("duplicate top-level definition `{}`", spec.name),
                    spec.span,
                ));
            }
            spec_order.push(spec.name.clone());
            all_order.push(spec.name.clone());
        }

        if !defn_map.contains_key("main") {
            return Err(CompileError::new(
                "type",
                "missing entrypoint `(defn main [] ...)`",
                Span::default(),
            ));
        }

        let no_tp = HashMap::new();
        let sccs = compute_callable_sccs(&all_order, &defn_map, &spec_map);
        let mut typed_defns: HashMap<String, TypedDefn> = HashMap::new();
        let mut typed_specs: HashMap<String, TypedDefSpec> = HashMap::new();

        for scc in sccs {
            let scc_set: HashSet<String> = scc.iter().cloned().collect();

            // Step 1: allocate monomorphic signatures for every defn/defspec in this SCC
            type SccSig = (Vec<(String, Type)>, Type, Type, bool);
            let mut scc_sigs: HashMap<String, SccSig> = HashMap::new();
            for name in &scc {
                let (ast_params, ast_ret_ty, is_spec, kind_kw) =
                    if let Some(defn) = defn_map.get(name) {
                        (&defn.params, defn.ret_ty.as_ref(), false, "defn")
                    } else {
                        let spec = spec_map[name];
                        (&spec.params, Some(&spec.ret_ty), true, "defspec")
                    };
                let mut seen_params = HashSet::new();
                let mut params = Vec::with_capacity(ast_params.len());
                let mut param_tys = Vec::with_capacity(ast_params.len());
                for p in ast_params {
                    if !seen_params.insert(p.name.clone()) {
                        return Err(CompileError::new(
                            "type",
                            format!("duplicate parameter `{}` in `{kind_kw} {name}`", p.name),
                            p.span,
                        ));
                    }
                    let ty = match &p.ty {
                        Some(te) => self.lower_type_expr(te, &no_tp)?,
                        None => self.fresh_ty(Constraint::Any),
                    };
                    param_tys.push(ty.clone());
                    params.push((p.name.clone(), ty));
                }
                let ret_ty = match ast_ret_ty {
                    Some(te) => self.lower_type_expr(te, &no_tp)?,
                    None => self.fresh_ty(Constraint::Any),
                };
                let fn_ty = Type::Func(param_tys, Box::new(ret_ty.clone()));
                self.global_env.insert(
                    name.clone(),
                    EnvEntry::SameSccDefn {
                        name: name.clone(),
                        ty: fn_ty.clone(),
                        is_spec,
                    },
                );
                scc_sigs.insert(name.clone(), (params, ret_ty, fn_ty, is_spec));
            }

            // Step 2: typecheck every defn/defspec contract and body in the SCC
            let mut raw_bodies: HashMap<String, Vec<TypedExpr>> = HashMap::new();
            let mut raw_contracts: HashMap<String, TypedContract> = HashMap::new();
            for name in &scc {
                let (params, ret_ty, _, is_spec) = scc_sigs[name].clone();
                let mut local_env = ScopeMap::new();
                for (pname, pty) in &params {
                    local_env.insert(pname.clone(), pty.clone());
                }
                if !is_spec {
                    let defn = defn_map[name];
                    let typed_contract =
                        self.check_contract(&defn.contract, &ret_ty, &mut local_env)?;
                    let (typed_body, body_ty) = self.check_body(&defn.body, &mut local_env)?;
                    self.unify(&ret_ty, &body_ty, defn.span)?;
                    raw_contracts.insert(name.clone(), typed_contract);
                    raw_bodies.insert(name.clone(), typed_body);
                } else {
                    let spec = spec_map[name];
                    let (typed_body, body_ty) = self.check_body(&spec.body, &mut local_env)?;
                    self.unify(&ret_ty, &body_ty, spec.span)?;
                    raw_bodies.insert(name.clone(), typed_body);
                }
            }

            // Step 3: generalize every defn/defspec in the SCC
            let mut scc_schemes: HashMap<String, Scheme> = HashMap::new();
            for name in &scc {
                let (_, _, fn_ty, is_spec) = &scc_sigs[name];
                let resolved_fn_ty = self.resolve_deep(fn_ty);
                let mut fvs = Vec::new();
                collect_free_vars(&resolved_fn_ty, &mut fvs);
                let quantified = fvs
                    .into_iter()
                    .map(|id| (id, self.var_constraint(id)))
                    .collect();
                let scheme = Scheme {
                    quantified,
                    ty: resolved_fn_ty,
                };
                scc_schemes.insert(name.clone(), scheme.clone());
                self.global_env.insert(
                    name.clone(),
                    EnvEntry::PolyDefn {
                        name: name.clone(),
                        scheme,
                        is_spec: *is_spec,
                    },
                );
            }

            // Step 4: resolve types and patch intra-SCC DefnRef/SpecRef type_args
            for name in &scc {
                let (params, ret_ty, _, is_spec) = &scc_sigs[name];
                let resolved_params = params
                    .iter()
                    .map(|(n, t)| (n.clone(), self.resolve_deep(t)))
                    .collect();
                let resolved_ret = self.resolve_deep(ret_ty);
                let mut body = raw_bodies.remove(name).unwrap();
                for expr in &mut body {
                    self.finalize_expr(expr, &scc_set, &scc_schemes);
                }
                if !is_spec {
                    let defn = defn_map[name];
                    let mut contract = raw_contracts.remove(name).unwrap();
                    self.finalize_contract(&mut contract, &scc_set, &scc_schemes);
                    typed_defns.insert(
                        name.clone(),
                        TypedDefn {
                            name: name.clone(),
                            effect: defn.effect,
                            scheme: scc_schemes[name].clone(),
                            params: resolved_params,
                            ghost_params: defn.params.iter().map(|p| p.is_ghost).collect(),
                            ret_ty: resolved_ret,
                            contract,
                            body,
                            span: defn.span,
                        },
                    );
                } else {
                    let spec = spec_map[name];
                    typed_specs.insert(
                        name.clone(),
                        TypedDefSpec {
                            name: name.clone(),
                            scheme: scc_schemes[name].clone(),
                            params: resolved_params,
                            ret_ty: resolved_ret,
                            body,
                            span: spec.span,
                        },
                    );
                }
            }
        }

        // Typecheck record and ADT invariants now that all `defn` and `defspec` schemes are in `global_env`.
        self.check_type_invariants(program)?;

        // Validate `main` signature is `(fn [] unit)`
        let main_defn = &typed_defns["main"];
        let expected_main = Type::Func(vec![], Box::new(Type::Prim(PrimType::Unit)));
        if main_defn.scheme.ty != expected_main || !main_defn.scheme.quantified.is_empty() {
            return Err(CompileError::new(
                "type",
                format!(
                    "`main` must have type `(fn [] unit)`, found `{}`",
                    main_defn.scheme.ty
                ),
                main_defn.span,
            ));
        }

        let mut var_constraints = HashMap::new();
        for (idx, state) in self.vars.iter().enumerate() {
            if let VarState::Unbound(c) = state {
                var_constraints.insert(TypeVarId(idx), *c);
            }
        }

        Ok(TypedProgram {
            records: self.records.clone(),
            adts: self.adts.clone(),
            defns: typed_defns,
            defn_order,
            specs: typed_specs,
            spec_order,
            var_constraints,
        })
    }

    fn check_type_invariants(&mut self, program: &Program) -> Result<(), CompileError> {
        let empty_scc: HashSet<String> = HashSet::new();
        let empty_schemes: HashMap<String, Scheme> = HashMap::new();

        for rec in &program.records {
            if rec.invariants.is_empty() {
                continue;
            }
            let fields = self.records[&rec.name].fields.clone();
            let mut env = ScopeMap::new();
            for (fname, fty) in &fields {
                env.insert(fname.clone(), fty.clone());
            }
            let mut typed_invs = Vec::with_capacity(rec.invariants.len());
            for inv in &rec.invariants {
                let mut exprs = Vec::with_capacity(inv.exprs.len());
                for e in &inv.exprs {
                    let mut te = self.check_expr(e, &mut env)?;
                    self.unify(&te.ty, &Type::Prim(PrimType::Bool), e.span)?;
                    self.finalize_expr(&mut te, &empty_scc, &empty_schemes);
                    exprs.push(te);
                }
                typed_invs.push(TypedInvariantClause {
                    binders: Vec::new(),
                    exprs,
                    span: inv.span,
                });
            }
            self.records.get_mut(&rec.name).unwrap().invariants = typed_invs;
        }

        for adt in &program.adts {
            let adt_tp_ids = self.adts[&adt.name].type_params.clone();
            let self_ty = Type::Named(
                adt.name.clone(),
                adt_tp_ids.iter().map(|&id| Type::Var(id)).collect(),
            );

            // Per-variant invariants
            for (v_idx, v) in adt.variants.iter().enumerate() {
                let Some(inv) = &v.invariant else {
                    continue;
                };
                let vfields = self.adts[&adt.name].variants[v_idx].fields.clone();
                let mut env = ScopeMap::new();
                for ((bname, _), fty) in inv.binders.iter().zip(vfields.iter()) {
                    if bname != "_" {
                        env.insert(bname.clone(), fty.clone());
                    }
                }
                let mut exprs = Vec::with_capacity(inv.exprs.len());
                for e in &inv.exprs {
                    let mut te = self.check_expr(e, &mut env)?;
                    self.unify(&te.ty, &Type::Prim(PrimType::Bool), e.span)?;
                    self.finalize_expr(&mut te, &empty_scc, &empty_schemes);
                    exprs.push(te);
                }
                self.adts.get_mut(&adt.name).unwrap().variants[v_idx].invariant =
                    Some(TypedInvariantClause {
                        binders: inv.binders.iter().map(|(n, _)| n.clone()).collect(),
                        exprs,
                        span: inv.span,
                    });
            }

            // Whole-type invariants
            if !adt.invariants.is_empty() {
                let mut typed_invs = Vec::with_capacity(adt.invariants.len());
                for inv in &adt.invariants {
                    let mut env = ScopeMap::new();
                    if let Some((self_name, _)) = inv.binders.first() {
                        if self_name != "_" {
                            env.insert(self_name.clone(), self_ty.clone());
                        }
                    }
                    let mut exprs = Vec::with_capacity(inv.exprs.len());
                    for e in &inv.exprs {
                        let mut te = self.check_expr(e, &mut env)?;
                        self.unify(&te.ty, &Type::Prim(PrimType::Bool), e.span)?;
                        self.finalize_expr(&mut te, &empty_scc, &empty_schemes);
                        exprs.push(te);
                    }
                    typed_invs.push(TypedInvariantClause {
                        binders: inv.binders.iter().map(|(n, _)| n.clone()).collect(),
                        exprs,
                        span: inv.span,
                    });
                }
                self.adts.get_mut(&adt.name).unwrap().invariants = typed_invs;
            }
        }
        Ok(())
    }

    fn finalize_expr(
        &mut self,
        expr: &mut TypedExpr,
        scc_set: &HashSet<String>,
        scc_schemes: &HashMap<String, Scheme>,
    ) {
        expr.ty = self.resolve_deep(&expr.ty);
        match &mut expr.kind {
            TypedExprKind::IntLit(_)
            | TypedExprKind::FloatLit(_)
            | TypedExprKind::BoolLit(_)
            | TypedExprKind::CharLit(_)
            | TypedExprKind::StrLit(_)
            | TypedExprKind::NilLit
            | TypedExprKind::LocalVar(_) => {}
            TypedExprKind::DefnRef { name, type_args }
            | TypedExprKind::SpecRef { name, type_args } => {
                if scc_set.contains(name) {
                    let scheme = &scc_schemes[name];
                    *type_args = scheme
                        .quantified
                        .iter()
                        .map(|(id, _)| Type::Var(*id))
                        .collect();
                } else {
                    for ta in type_args.iter_mut() {
                        *ta = self.resolve_deep(ta);
                    }
                }
            }
            TypedExprKind::BuiltinRef { type_args, .. }
            | TypedExprKind::RecordCtorRef { type_args, .. }
            | TypedExprKind::VariantCtorRef { type_args, .. } => {
                for ta in type_args.iter_mut() {
                    *ta = self.resolve_deep(ta);
                }
            }
            TypedExprKind::Tuple(elems) | TypedExprKind::Array(elems) => {
                for e in elems.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
            TypedExprKind::TupleGet { target, .. } => {
                self.finalize_expr(target, scc_set, scc_schemes);
            }
            TypedExprKind::RecordGet {
                target, type_args, ..
            } => {
                self.finalize_expr(target, scc_set, scc_schemes);
                for ta in type_args.iter_mut() {
                    *ta = self.resolve_deep(ta);
                }
            }
            TypedExprKind::Match { scrutinee, arms } => {
                self.finalize_expr(scrutinee, scc_set, scc_schemes);
                for arm in arms.iter_mut() {
                    self.finalize_pattern(&mut arm.pattern);
                    for e in arm.body.iter_mut() {
                        self.finalize_expr(e, scc_set, scc_schemes);
                    }
                }
            }
            TypedExprKind::Let { bindings, body } => {
                for (_, ty, init) in bindings.iter_mut() {
                    *ty = self.resolve_deep(ty);
                    self.finalize_expr(init, scc_set, scc_schemes);
                }
                for e in body.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
            TypedExprKind::LetRec { bindings, body } => {
                for b in bindings.iter_mut() {
                    b.fn_ty = self.resolve_deep(&b.fn_ty);
                    for (_, pty) in b.params.iter_mut() {
                        *pty = self.resolve_deep(pty);
                    }
                    b.ret_ty = self.resolve_deep(&b.ret_ty);
                    self.finalize_contract(&mut b.contract, scc_set, scc_schemes);
                    for e in b.body.iter_mut() {
                        self.finalize_expr(e, scc_set, scc_schemes);
                    }
                }
                for e in body.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
            TypedExprKind::Fn {
                params,
                ret_ty,
                body,
            } => {
                for (_, ty) in params.iter_mut() {
                    *ty = self.resolve_deep(ty);
                }
                *ret_ty = self.resolve_deep(ret_ty);
                for e in body.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
            TypedExprKind::If {
                cond,
                then_br,
                else_br,
            } => {
                self.finalize_expr(cond, scc_set, scc_schemes);
                self.finalize_expr(then_br, scc_set, scc_schemes);
                self.finalize_expr(else_br, scc_set, scc_schemes);
            }
            TypedExprKind::Do(exprs) => {
                for e in exprs.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
            TypedExprKind::Call { callee, args } => {
                self.finalize_expr(callee, scc_set, scc_schemes);
                for a in args.iter_mut() {
                    self.finalize_expr(a, scc_set, scc_schemes);
                }
            }
            TypedExprKind::Implies { lhs, rhs } | TypedExprKind::Iff { lhs, rhs } => {
                self.finalize_expr(lhs, scc_set, scc_schemes);
                self.finalize_expr(rhs, scc_set, scc_schemes);
            }
            TypedExprKind::Forall { binders, body } | TypedExprKind::Exists { binders, body } => {
                for (_, ty) in binders.iter_mut() {
                    *ty = self.resolve_deep(ty);
                }
                self.finalize_expr(body, scc_set, scc_schemes);
            }
            TypedExprKind::Ghost(inner) => {
                self.finalize_expr(inner, scc_set, scc_schemes);
            }
            TypedExprKind::LetGhost { bindings, body } => {
                for (_, ty, init) in bindings.iter_mut() {
                    *ty = self.resolve_deep(ty);
                    self.finalize_expr(init, scc_set, scc_schemes);
                }
                for e in body.iter_mut() {
                    self.finalize_expr(e, scc_set, scc_schemes);
                }
            }
        }
    }

    fn check_contract(
        &mut self,
        contract: &crate::ast::Contract,
        ret_ty: &Type,
        env: &mut ScopeMap<String, Type>,
    ) -> Result<TypedContract, CompileError> {
        let mut requires = Vec::with_capacity(contract.requires.len());
        for req in &contract.requires {
            let te = self.check_expr(req, env)?;
            self.unify(&te.ty, &Type::Prim(PrimType::Bool), req.span)?;
            requires.push(te);
        }
        let mut ensures = Vec::with_capacity(contract.ensures.len());
        for ens in &contract.ensures {
            let mut ens_env = env.enter();
            if let Some((rb, _)) = &ens.ret_binder {
                ens_env.insert(rb.clone(), ret_ty.clone());
            }
            let mut exprs = Vec::with_capacity(ens.exprs.len());
            for e in &ens.exprs {
                let te = self.check_expr(e, &mut ens_env)?;
                self.unify(&te.ty, &Type::Prim(PrimType::Bool), e.span)?;
                exprs.push(te);
            }
            ensures.push(TypedEnsuresClause {
                ret_binder: ens.ret_binder.as_ref().map(|(n, _)| n.clone()),
                exprs,
                span: ens.span,
            });
        }
        Ok(TypedContract { requires, ensures })
    }

    fn finalize_contract(
        &mut self,
        contract: &mut TypedContract,
        scc_set: &HashSet<String>,
        scc_schemes: &HashMap<String, Scheme>,
    ) {
        for req in &mut contract.requires {
            self.finalize_expr(req, scc_set, scc_schemes);
        }
        for ens in &mut contract.ensures {
            for e in &mut ens.exprs {
                self.finalize_expr(e, scc_set, scc_schemes);
            }
        }
    }

    fn check_body(
        &mut self,
        body: &[Spanned<Expr>],
        env: &mut ScopeMap<String, Type>,
    ) -> Result<(Vec<TypedExpr>, Type), CompileError> {
        let mut typed = Vec::with_capacity(body.len());
        let mut last_ty = Type::Prim(PrimType::Unit);
        for expr in body {
            let te = self.check_expr(expr, env)?;
            last_ty = te.ty.clone();
            typed.push(te);
        }
        Ok((typed, last_ty))
    }

    fn check_expr(
        &mut self,
        expr: &Spanned<Expr>,
        env: &mut ScopeMap<String, Type>,
    ) -> Result<TypedExpr, CompileError> {
        let span = expr.span;
        let no_tp = HashMap::new();
        match &expr.node {
            Expr::IntLit(v, width) => {
                let ty = match width {
                    Some(IntWidth::I32) => Type::Prim(PrimType::I32),
                    Some(IntWidth::I64) => Type::Prim(PrimType::I64),
                    None => self.fresh_ty(Constraint::SPEC_INT),
                };
                Ok(TypedExpr {
                    kind: TypedExprKind::IntLit(*v),
                    ty,
                    span,
                })
            }
            Expr::FloatLit(v, width) => {
                let ty = match width {
                    Some(FloatWidth::F32) => Type::Prim(PrimType::F32),
                    Some(FloatWidth::F64) => Type::Prim(PrimType::F64),
                    None => self.fresh_ty(Constraint::FLOAT),
                };
                Ok(TypedExpr {
                    kind: TypedExprKind::FloatLit(*v),
                    ty,
                    span,
                })
            }
            Expr::BoolLit(b) => Ok(TypedExpr {
                kind: TypedExprKind::BoolLit(*b),
                ty: Type::Prim(PrimType::Bool),
                span,
            }),
            Expr::CharLit(c) => Ok(TypedExpr {
                kind: TypedExprKind::CharLit(*c),
                ty: Type::Prim(PrimType::Char),
                span,
            }),
            Expr::StrLit(s) => Ok(TypedExpr {
                kind: TypedExprKind::StrLit(s.clone()),
                ty: Type::Prim(PrimType::Str),
                span,
            }),
            Expr::NilLit => Ok(TypedExpr {
                kind: TypedExprKind::NilLit,
                ty: Type::Prim(PrimType::Unit),
                span,
            }),
            Expr::Var(name) => self.check_var(name, span, env),
            Expr::Tuple(elems) => {
                let mut typed_elems = Vec::with_capacity(elems.len());
                let mut elem_tys = Vec::with_capacity(elems.len());
                for e in elems {
                    let te = self.check_expr(e, env)?;
                    elem_tys.push(te.ty.clone());
                    typed_elems.push(te);
                }
                Ok(TypedExpr {
                    kind: TypedExprKind::Tuple(typed_elems),
                    ty: Type::Tuple(elem_tys),
                    span,
                })
            }
            Expr::Array(elems) => {
                let elem_ty = self.fresh_ty(Constraint::Any);
                let mut typed_elems = Vec::with_capacity(elems.len());
                for e in elems {
                    let te = self.check_expr(e, env)?;
                    self.unify(&elem_ty, &te.ty, e.span)?;
                    typed_elems.push(te);
                }
                Ok(TypedExpr {
                    kind: TypedExprKind::Array(typed_elems),
                    ty: Type::Array(Box::new(elem_ty)),
                    span,
                })
            }
            Expr::FieldGet { target, field } => {
                let ttarget = self.check_expr(target, env)?;
                let target_ty = self.resolve_shallow(&ttarget.ty);
                match field {
                    FieldAccess::Index(idx, fspan) => match target_ty {
                        Type::Tuple(elems) => {
                            if *idx >= elems.len() {
                                return Err(CompileError::new(
                                    "type",
                                    format!(
                                        "tuple index {idx} out of bounds for tuple of arity {}",
                                        elems.len()
                                    ),
                                    *fspan,
                                ));
                            }
                            Ok(TypedExpr {
                                kind: TypedExprKind::TupleGet {
                                    target: Box::new(ttarget),
                                    index: *idx,
                                },
                                ty: elems[*idx].clone(),
                                span,
                            })
                        }
                        Type::Var(_) => Err(CompileError::new(
                            "type",
                            format!(
                                "cannot infer tuple arity for `(get ... {idx})`; add a type annotation or use `match`"
                            ),
                            span,
                        )),
                        other => {
                            let d = self.resolve_deep(&other);
                            Err(CompileError::new(
                                "type",
                                format!("cannot index non-tuple type `{d}`"),
                                span,
                            ))
                        }
                    },
                    FieldAccess::Name(fname, fspan) => {
                        let (rec_name, type_args) = match target_ty {
                            Type::Named(rname, targs) => {
                                if !self.records.contains_key(&rname) {
                                    return Err(CompileError::new(
                                        "type",
                                        format!(
                                            "`{rname}` is not a record; use `match` for ADT values"
                                        ),
                                        span,
                                    ));
                                }
                                (rname, targs)
                            }
                            Type::Var(_) => {
                                // Infer the record type if a unique record defines `fname`.
                                let mut matches: Vec<String> = self
                                    .records
                                    .values()
                                    .filter(|r| r.fields.iter().any(|(n, _)| n == fname))
                                    .map(|r| r.name.clone())
                                    .collect();
                                matches.sort();
                                match matches.len() {
                                    0 => {
                                        return Err(CompileError::new(
                                            "type",
                                            format!("no record defines field `{fname}`"),
                                            *fspan,
                                        ));
                                    }
                                    1 => {
                                        let rname = matches.pop().unwrap();
                                        let tp_len = self.records[&rname].type_params.len();
                                        let fresh_args: Vec<Type> = (0..tp_len)
                                            .map(|_| self.fresh_ty(Constraint::Any))
                                            .collect();
                                        let rec_ty = Type::Named(rname.clone(), fresh_args.clone());
                                        self.unify(&ttarget.ty, &rec_ty, target.span)?;
                                        (rname, fresh_args)
                                    }
                                    _ => {
                                        return Err(CompileError::new(
                                            "type",
                                            format!(
                                                "ambiguous record field `{fname}` (defined in {}); add a type annotation",
                                                matches.join(", ")
                                            ),
                                            *fspan,
                                        ));
                                    }
                                }
                            }
                            other => {
                                let d = self.resolve_deep(&other);
                                return Err(CompileError::new(
                                    "type",
                                    format!(
                                        "cannot access field `{fname}` on non-record type `{d}`"
                                    ),
                                    span,
                                ));
                            }
                        };

                        let rec_def = self.records[&rec_name].clone();
                        let Some((f_idx, (_, raw_fty))) = rec_def
                            .fields
                            .iter()
                            .enumerate()
                            .find(|(_, (n, _))| n == fname)
                        else {
                            return Err(CompileError::new(
                                "type",
                                format!("record `{rec_name}` has no field `{fname}`"),
                                *fspan,
                            ));
                        };

                        let mut subst = HashMap::new();
                        for (&tv, arg) in rec_def.type_params.iter().zip(type_args.iter()) {
                            subst.insert(tv, arg.clone());
                        }
                        let field_ty = subst_type(raw_fty, &subst);
                        Ok(TypedExpr {
                            kind: TypedExprKind::RecordGet {
                                target: Box::new(ttarget),
                                record_name: rec_name,
                                type_args,
                                field_index: f_idx,
                            },
                            ty: field_ty,
                            span,
                        })
                    }
                }
            }
            Expr::Match { scrutinee, arms } => {
                let tscrut = self.check_expr(scrutinee, env)?;
                let result_ty = self.fresh_ty(Constraint::Any);
                let mut typed_arms = Vec::with_capacity(arms.len());

                for arm in arms {
                    let mut bindings: HashMap<String, Type> = HashMap::new();
                    let tpat = self.check_pattern(&arm.pattern, &tscrut.ty, &mut bindings)?;
                    let mut arm_env = env.enter();
                    for (bname, bty) in bindings {
                        arm_env.insert(bname, bty);
                    }
                    let (tbody, body_ty) = self.check_body(&arm.body, &mut arm_env)?;
                    self.unify(&result_ty, &body_ty, arm.span)?;
                    typed_arms.push(TypedMatchArm {
                        pattern: tpat,
                        body: tbody,
                        span: arm.span,
                    });
                }

                // Exhaustiveness check after all arm patterns have unified with scrutinee type
                let resolved_scrut = self.resolve_deep(&tscrut.ty);
                let matrix: Vec<Vec<TypedPattern>> =
                    typed_arms.iter().map(|a| vec![a.pattern.clone()]).collect();
                if let Some(witness) = self.find_missing_pattern(&[resolved_scrut], &matrix) {
                    return Err(CompileError::new(
                        "type",
                        format!(
                            "non-exhaustive `match`: pattern `{}` not covered",
                            witness[0]
                        ),
                        span,
                    ));
                }

                Ok(TypedExpr {
                    kind: TypedExprKind::Match {
                        scrutinee: Box::new(tscrut),
                        arms: typed_arms,
                    },
                    ty: result_ty,
                    span,
                })
            }
            Expr::Let { bindings, body } => {
                let mut inner_env = env.enter();
                let mut typed_bindings = Vec::with_capacity(bindings.len());
                for b in bindings {
                    let val = self.check_expr(&b.value, &mut inner_env)?;
                    let bind_ty = if let Some(ann) = &b.ty {
                        let expected = self.lower_type_expr(ann, &no_tp)?;
                        self.unify(&expected, &val.ty, b.span)?;
                        expected
                    } else {
                        val.ty.clone()
                    };
                    inner_env.insert(b.name.clone(), bind_ty.clone());
                    typed_bindings.push((b.name.clone(), bind_ty, val));
                }
                let (typed_body, last_ty) = self.check_body(body, &mut inner_env)?;
                Ok(TypedExpr {
                    kind: TypedExprKind::Let {
                        bindings: typed_bindings,
                        body: typed_body,
                    },
                    ty: last_ty,
                    span,
                })
            }
            Expr::LetRec { bindings, body } => {
                let mut inner_env = env.enter();
                let mut seen_names = HashSet::new();
                let mut binding_tys = Vec::with_capacity(bindings.len());
                for b in bindings {
                    if !seen_names.insert(b.name.clone()) {
                        return Err(CompileError::new(
                            "type",
                            format!("duplicate binding `{}` in `letrec`", b.name),
                            b.span,
                        ));
                    }
                    let ty = match &b.ty {
                        Some(ann) => self.lower_type_expr(ann, &no_tp)?,
                        None => self.fresh_ty(Constraint::Any),
                    };
                    inner_env.insert(b.name.clone(), ty.clone());
                    binding_tys.push(ty);
                }

                let mut typed_bindings = Vec::with_capacity(bindings.len());
                for (b, expected_fn_ty) in bindings.iter().zip(binding_tys) {
                    let mut fn_env = inner_env.enter();
                    let mut seen_params = HashSet::new();
                    let mut typed_params = Vec::with_capacity(b.params.len());
                    let mut param_tys = Vec::with_capacity(b.params.len());
                    for p in &b.params {
                        if !seen_params.insert(p.name.clone()) {
                            return Err(CompileError::new(
                                "type",
                                format!(
                                    "duplicate parameter `{}` in `letrec` binding `{}`",
                                    p.name, b.name
                                ),
                                p.span,
                            ));
                        }
                        let pty = match &p.ty {
                            Some(te) => self.lower_type_expr(te, &no_tp)?,
                            None => self.fresh_ty(Constraint::Any),
                        };
                        fn_env.insert(p.name.clone(), pty.clone());
                        param_tys.push(pty.clone());
                        typed_params.push((p.name.clone(), pty));
                    }
                    let final_ret = if let Some(ann) = &b.ret_ty {
                        self.lower_type_expr(ann, &no_tp)?
                    } else {
                        self.fresh_ty(Constraint::Any)
                    };
                    let typed_contract =
                        self.check_contract(&b.contract, &final_ret, &mut fn_env)?;
                    let (typed_fn_body, body_ty) = self.check_body(&b.body, &mut fn_env)?;
                    self.unify(&final_ret, &body_ty, b.fn_span)?;
                    let inferred_fn_ty = Type::Func(param_tys, Box::new(final_ret.clone()));
                    self.unify(&expected_fn_ty, &inferred_fn_ty, b.span)?;
                    typed_bindings.push(TypedLetRecBinding {
                        name: b.name.clone(),
                        effect: b.effect,
                        fn_ty: expected_fn_ty,
                        params: typed_params,
                        ret_ty: final_ret,
                        contract: typed_contract,
                        body: typed_fn_body,
                        span: b.span,
                    });
                }

                let (typed_body, last_ty) = self.check_body(body, &mut inner_env)?;
                Ok(TypedExpr {
                    kind: TypedExprKind::LetRec {
                        bindings: typed_bindings,
                        body: typed_body,
                    },
                    ty: last_ty,
                    span,
                })
            }
            Expr::Fn {
                params,
                ret_ty,
                body,
            } => {
                let mut inner_env = env.enter();
                let mut seen = HashSet::new();
                let mut typed_params = Vec::with_capacity(params.len());
                let mut param_tys = Vec::with_capacity(params.len());
                for p in params {
                    if !seen.insert(p.name.clone()) {
                        return Err(CompileError::new(
                            "type",
                            format!("duplicate parameter `{}` in `fn`", p.name),
                            p.span,
                        ));
                    }
                    let ty = match &p.ty {
                        Some(te) => self.lower_type_expr(te, &no_tp)?,
                        None => self.fresh_ty(Constraint::Any),
                    };
                    inner_env.insert(p.name.clone(), ty.clone());
                    param_tys.push(ty.clone());
                    typed_params.push((p.name.clone(), ty));
                }
                let (typed_body, body_ty) = self.check_body(body, &mut inner_env)?;
                let final_ret = if let Some(ann) = ret_ty {
                    let expected = self.lower_type_expr(ann, &no_tp)?;
                    self.unify(&expected, &body_ty, span)?;
                    expected
                } else {
                    body_ty
                };
                let fn_ty = Type::Func(param_tys, Box::new(final_ret.clone()));
                Ok(TypedExpr {
                    kind: TypedExprKind::Fn {
                        params: typed_params,
                        ret_ty: final_ret,
                        body: typed_body,
                    },
                    ty: fn_ty,
                    span,
                })
            }
            Expr::If {
                cond,
                then_br,
                else_br,
            } => {
                let tcond = self.check_expr(cond, env)?;
                self.unify(&Type::Prim(PrimType::Bool), &tcond.ty, cond.span)?;
                let tthen = self.check_expr(then_br, env)?;
                let telse = self.check_expr(else_br, env)?;
                self.unify(&tthen.ty, &telse.ty, span)?;
                let ty = tthen.ty.clone();
                Ok(TypedExpr {
                    kind: TypedExprKind::If {
                        cond: Box::new(tcond),
                        then_br: Box::new(tthen),
                        else_br: Box::new(telse),
                    },
                    ty,
                    span,
                })
            }
            Expr::Do(exprs) => {
                let (typed_exprs, last_ty) = self.check_body(exprs, env)?;
                Ok(TypedExpr {
                    kind: TypedExprKind::Do(typed_exprs),
                    ty: last_ty,
                    span,
                })
            }
            Expr::As { ty, expr: inner } => {
                let expected = self.lower_type_expr(ty, &no_tp)?;
                let mut tinner = self.check_expr(inner, env)?;
                self.unify(&expected, &tinner.ty, span)?;
                tinner.ty = expected;
                Ok(tinner)
            }
            Expr::Call { callee, args } => {
                let tcallee = if matches!(&callee.node, Expr::Var(s) if s == "-")
                    && args.len() == 1
                    && !env.contains_key("-")
                    && !self.global_env.contains_key("-")
                {
                    let (bty, type_args) = self.instantiate_builtin(Builtin::Neg);
                    TypedExpr {
                        kind: TypedExprKind::BuiltinRef {
                            builtin: Builtin::Neg,
                            type_args,
                        },
                        ty: bty,
                        span: callee.span,
                    }
                } else {
                    self.check_expr(callee, env)?
                };

                let mut targs = Vec::with_capacity(args.len());
                let mut arg_tys = Vec::with_capacity(args.len());
                for a in args {
                    let ta = self.check_expr(a, env)?;
                    arg_tys.push(ta.ty.clone());
                    targs.push(ta);
                }

                let ret_ty = self.fresh_ty(Constraint::Any);
                let expected_callee = Type::Func(arg_tys, Box::new(ret_ty.clone()));
                self.unify(&tcallee.ty, &expected_callee, span)?;

                Ok(TypedExpr {
                    kind: TypedExprKind::Call {
                        callee: Box::new(tcallee),
                        args: targs,
                    },
                    ty: ret_ty,
                    span,
                })
            }
            Expr::Implies { lhs, rhs } => {
                let tl = self.check_expr(lhs, env)?;
                self.unify(&tl.ty, &Type::Prim(PrimType::Bool), lhs.span)?;
                let tr = self.check_expr(rhs, env)?;
                self.unify(&tr.ty, &Type::Prim(PrimType::Bool), rhs.span)?;
                Ok(TypedExpr {
                    kind: TypedExprKind::Implies {
                        lhs: Box::new(tl),
                        rhs: Box::new(tr),
                    },
                    ty: Type::Prim(PrimType::Bool),
                    span,
                })
            }
            Expr::Iff { lhs, rhs } => {
                let tl = self.check_expr(lhs, env)?;
                self.unify(&tl.ty, &Type::Prim(PrimType::Bool), lhs.span)?;
                let tr = self.check_expr(rhs, env)?;
                self.unify(&tr.ty, &Type::Prim(PrimType::Bool), rhs.span)?;
                Ok(TypedExpr {
                    kind: TypedExprKind::Iff {
                        lhs: Box::new(tl),
                        rhs: Box::new(tr),
                    },
                    ty: Type::Prim(PrimType::Bool),
                    span,
                })
            }
            Expr::Forall { binders, body } | Expr::Exists { binders, body } => {
                let is_forall = matches!(expr.node, Expr::Forall { .. });
                let mut inner_env = env.enter();
                let mut typed_binders = Vec::with_capacity(binders.len());
                for b in binders {
                    let bty = match &b.ty {
                        Some(te) => self.lower_type_expr(te, &no_tp)?,
                        None => self.fresh_ty(Constraint::Any),
                    };
                    inner_env.insert(b.name.clone(), bty.clone());
                    typed_binders.push((b.name.clone(), bty));
                }
                let tbody = self.check_expr(body, &mut inner_env)?;
                self.unify(&tbody.ty, &Type::Prim(PrimType::Bool), body.span)?;
                let kind = if is_forall {
                    TypedExprKind::Forall {
                        binders: typed_binders,
                        body: Box::new(tbody),
                    }
                } else {
                    TypedExprKind::Exists {
                        binders: typed_binders,
                        body: Box::new(tbody),
                    }
                };
                Ok(TypedExpr {
                    kind,
                    ty: Type::Prim(PrimType::Bool),
                    span,
                })
            }
            Expr::Ghost(inner) => {
                let ti = self.check_expr(inner, env)?;
                let ty = ti.ty.clone();
                Ok(TypedExpr {
                    kind: TypedExprKind::Ghost(Box::new(ti)),
                    ty,
                    span,
                })
            }
            Expr::LetGhost { bindings, body } => {
                let mut inner_env = env.enter();
                let mut typed_bindings = Vec::with_capacity(bindings.len());
                for b in bindings {
                    let tval = self.check_expr(&b.value, &mut inner_env)?;
                    let bty = if let Some(ann) = &b.ty {
                        let expected = self.lower_type_expr(ann, &no_tp)?;
                        self.unify(&expected, &tval.ty, b.span)?;
                        expected
                    } else {
                        tval.ty.clone()
                    };
                    inner_env.insert(b.name.clone(), bty.clone());
                    typed_bindings.push((b.name.clone(), bty, tval));
                }
                let (typed_body, last_ty) = self.check_body(body, &mut inner_env)?;
                Ok(TypedExpr {
                    kind: TypedExprKind::LetGhost {
                        bindings: typed_bindings,
                        body: typed_body,
                    },
                    ty: last_ty,
                    span,
                })
            }
        }
    }

    fn check_var(
        &mut self,
        name: &str,
        span: Span,
        env: &ScopeMap<String, Type>,
    ) -> Result<TypedExpr, CompileError> {
        if let Some(ty) = env.get(name) {
            return Ok(TypedExpr {
                kind: TypedExprKind::LocalVar(name.to_string()),
                ty: ty.clone(),
                span,
            });
        }
        if let Some(entry) = self.global_env.get(name) {
            match entry {
                EnvEntry::SameSccDefn { name, ty, is_spec } => Ok(TypedExpr {
                    kind: if *is_spec {
                        TypedExprKind::SpecRef {
                            name: name.clone(),
                            type_args: vec![],
                        }
                    } else {
                        TypedExprKind::DefnRef {
                            name: name.clone(),
                            type_args: vec![],
                        }
                    },
                    ty: ty.clone(),
                    span,
                }),
                EnvEntry::PolyDefn {
                    name,
                    scheme,
                    is_spec,
                } => {
                    let (ty, type_args) = instantiate_scheme(&mut self.vars, scheme);
                    Ok(TypedExpr {
                        kind: if *is_spec {
                            TypedExprKind::SpecRef {
                                name: name.clone(),
                                type_args,
                            }
                        } else {
                            TypedExprKind::DefnRef {
                                name: name.clone(),
                                type_args,
                            }
                        },
                        ty,
                        span,
                    })
                }
                EnvEntry::Ctor { kind, scheme } => {
                    let (ty, type_args) = instantiate_scheme(&mut self.vars, scheme);
                    let expr_kind = match kind {
                        CtorKind::Record { record_name } => TypedExprKind::RecordCtorRef {
                            record_name: record_name.clone(),
                            type_args,
                        },
                        CtorKind::Variant {
                            adt_name,
                            variant_idx,
                            variant_name,
                        } => TypedExprKind::VariantCtorRef {
                            adt_name: adt_name.clone(),
                            variant_idx: *variant_idx,
                            variant_name: variant_name.clone(),
                            type_args,
                        },
                    };
                    Ok(TypedExpr {
                        kind: expr_kind,
                        ty,
                        span,
                    })
                }
            }
        } else if let Some(builtin) = Builtin::from_name(name) {
            let (ty, type_args) = self.instantiate_builtin(builtin);
            Ok(TypedExpr {
                kind: TypedExprKind::BuiltinRef { builtin, type_args },
                ty,
                span,
            })
        } else {
            Err(CompileError::new(
                "type",
                format!("unbound identifier `{name}`"),
                span,
            ))
        }
    }
}

fn collect_named_type_refs(ty: &Type, out: &mut Vec<String>) {
    match ty {
        Type::Prim(_) | Type::Var(_) => {}
        Type::Array(elem) => collect_named_type_refs(elem, out),
        Type::Tuple(elems) => {
            for e in elems {
                collect_named_type_refs(e, out);
            }
        }
        Type::Func(params, ret) => {
            for p in params {
                collect_named_type_refs(p, out);
            }
            collect_named_type_refs(ret, out);
        }
        Type::Named(name, args) => {
            out.push(name.clone());
            for a in args {
                collect_named_type_refs(a, out);
            }
        }
    }
}

fn contains_type_var(ty: &Type) -> bool {
    match ty {
        Type::Var(_) => true,
        Type::Prim(_) => false,
        Type::Array(elem) => contains_type_var(elem),
        Type::Tuple(elems) | Type::Named(_, elems) => elems.iter().any(contains_type_var),
        Type::Func(params, ret) => params.iter().any(contains_type_var) || contains_type_var(ret),
    }
}

fn check_non_growing_recursive_args(
    caller: &str,
    caller_scc: usize,
    ty: &Type,
    scc_of: &HashMap<&str, usize>,
    span: Span,
) -> Result<(), CompileError> {
    match ty {
        Type::Prim(_) | Type::Var(_) => Ok(()),
        Type::Array(elem) => {
            check_non_growing_recursive_args(caller, caller_scc, elem, scc_of, span)
        }
        Type::Tuple(elems) => {
            for e in elems {
                check_non_growing_recursive_args(caller, caller_scc, e, scc_of, span)?;
            }
            Ok(())
        }
        Type::Func(params, ret) => {
            for p in params {
                check_non_growing_recursive_args(caller, caller_scc, p, scc_of, span)?;
            }
            check_non_growing_recursive_args(caller, caller_scc, ret, scc_of, span)
        }
        Type::Named(callee, args) => {
            if scc_of.get(callee.as_str()).copied() == Some(caller_scc) {
                for arg in args {
                    if !matches!(arg, Type::Var(_)) && contains_type_var(arg) {
                        return Err(CompileError::new(
                            "type",
                            format!(
                                "non-regular recursive type `{caller}`: recursive reference `{ty}` passes a compound type argument containing a type parameter (`{arg}`)"
                            ),
                            span,
                        ));
                    }
                }
            }
            for arg in args {
                check_non_growing_recursive_args(caller, caller_scc, arg, scc_of, span)?;
            }
            Ok(())
        }
    }
}
