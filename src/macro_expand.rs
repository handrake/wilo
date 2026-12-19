use std::collections::{HashMap, HashSet};

use crate::ast::{FloatWidth, IntWidth};
use crate::scope::{ScopeMap, ScopeSet};
use crate::sexpr::{SExpr, SExprKind};
use crate::span::{CompileError, Span};
use crate::typecheck::Builtin;

pub const MAX_EXPANSION_DEPTH: usize = 128;

const RESERVED_MACRO_NAMES: &[&str] = &[
    "defn",
    "defrecord",
    "deftype",
    "defmacro",
    "fn",
    "let",
    "letrec",
    "if",
    "do",
    "as",
    "and",
    "or",
    "tuple",
    "get",
    "match",
    "array",
    "splice",
    "true",
    "false",
    "nil",
    "...",
    "_",
];

pub fn expand(forms: &[SExpr]) -> Result<Vec<SExpr>, CompileError> {
    let mut expander = Expander::new(forms);
    let remaining = expander.collect_macros(forms)?;
    let mut out = Vec::new();
    for form in remaining {
        expander.expand_top_level(form, 0, &mut out)?;
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct MacroDef {
    name: String,
    clauses: Vec<MacroClause>,
}

#[derive(Debug, Clone)]
struct MacroClause {
    pattern: MacroPat,
    template: MacroTmpl,
}

#[derive(Debug, Clone)]
enum MacroPat {
    Wildcard,
    LiteralIdent(String),
    Var(String),
    Int(i128, Option<IntWidth>),
    Float(f64, Option<FloatWidth>),
    Char(char),
    Str(String),
    Caret(Box<MacroPat>),
    Seq {
        is_vector: bool,
        prefix: Vec<MacroPat>,
        repeat: Option<Box<MacroPat>>,
        suffix: Vec<MacroPat>,
    },
}

#[derive(Debug, Clone)]
enum MacroTmpl {
    Atom(SExprKind),
    Var(String, usize),
    Caret(Box<MacroTmpl>),
    Seq {
        is_vector: bool,
        elems: Vec<TmplElem>,
    },
}

#[derive(Debug, Clone)]
enum TmplElem {
    Single(MacroTmpl),
    Repeat(MacroTmpl),
}

#[derive(Debug, Clone)]
enum MatchVal {
    One(SExpr),
    Rep(Vec<MatchVal>),
}

struct Expander {
    macros: HashMap<String, MacroDef>,
    next_mark: u32,
    next_hygiene_id: u32,
    used_idents: HashSet<String>,
}

impl Expander {
    fn new(forms: &[SExpr]) -> Self {
        let mut used_idents = HashSet::new();
        for form in forms {
            collect_all_idents(form, &mut used_idents);
        }
        Self {
            macros: HashMap::new(),
            next_mark: 1,
            next_hygiene_id: 1,
            used_idents,
        }
    }

    fn fresh_mark(&mut self) -> u32 {
        let m = self.next_mark;
        self.next_mark += 1;
        m
    }

    fn fresh_hygiene_id(&mut self) -> u32 {
        let id = self.next_hygiene_id;
        self.next_hygiene_id += 1;
        id
    }

    fn fresh_hygienic_name(&mut self, orig: &str) -> String {
        loop {
            let id = self.fresh_hygiene_id();
            let candidate = format!("{orig}__m{id}");
            if self.used_idents.insert(candidate.clone()) {
                return candidate;
            }
        }
    }

    fn collect_macros(&mut self, forms: &[SExpr]) -> Result<Vec<SExpr>, CompileError> {
        let mut remaining = Vec::new();
        for form in forms {
            if let Some(items) = form.as_list()
                && items.first().and_then(SExpr::as_ident) == Some("defmacro")
            {
                let def = self.parse_defmacro(items, form.span)?;
                if self.macros.contains_key(&def.name) {
                    return Err(CompileError::new(
                        "macro",
                        format!("duplicate macro definition `{}`", def.name),
                        form.span,
                    ));
                }
                self.macros.insert(def.name.clone(), def);
                continue;
            }
            remaining.push(form.clone());
        }
        Ok(remaining)
    }

    fn parse_defmacro(&self, items: &[SExpr], span: Span) -> Result<MacroDef, CompileError> {
        if items.len() < 4 {
            return Err(CompileError::new(
                "macro",
                "`defmacro` requires a name and at least one pattern/template clause",
                span,
            ));
        }
        let Some(name) = items[1].as_ident() else {
            return Err(CompileError::new(
                "macro",
                "expected macro name after `defmacro`",
                items[1].span,
            ));
        };
        if RESERVED_MACRO_NAMES.contains(&name) {
            return Err(CompileError::new(
                "macro",
                format!("cannot define macro with reserved name `{name}`"),
                items[1].span,
            ));
        }
        if Builtin::from_name(name).is_some() {
            return Err(CompileError::new(
                "macro",
                format!("macro `{name}` collides with built-in"),
                items[1].span,
            ));
        }

        let mut pos = 2;
        let mut literals = HashSet::new();
        if items.get(pos).and_then(SExpr::as_ident) == Some(":literals") {
            pos += 1;
            let Some(lit_vec) = items.get(pos) else {
                return Err(CompileError::new(
                    "macro",
                    "expected `[...]` literal list after `:literals`",
                    span,
                ));
            };
            let Some(lit_items) = lit_vec.as_vector() else {
                return Err(CompileError::new(
                    "macro",
                    "expected `[...]` vector after `:literals`",
                    lit_vec.span,
                ));
            };
            for li in lit_items {
                let Some(kw) = li.as_ident() else {
                    return Err(CompileError::new(
                        "macro",
                        "`:literals` entries must be identifiers",
                        li.span,
                    ));
                };
                if kw == "_" || kw == "..." {
                    return Err(CompileError::new(
                        "macro",
                        format!("`{kw}` cannot be listed in `:literals`"),
                        li.span,
                    ));
                }
                literals.insert(kw.to_string());
            }
            pos += 1;
        }

        if pos >= items.len() {
            return Err(CompileError::new(
                "macro",
                format!("`defmacro {name}` requires at least one clause"),
                span,
            ));
        }

        let mut clauses = Vec::new();
        if items[pos].as_vector().is_some() {
            // Single-clause shorthand: (defmacro name (:literals [...])? [pat ...] template)
            if items.len() != pos + 2 {
                return Err(CompileError::new(
                    "macro",
                    format!(
                        "`defmacro {name}` single-clause shorthand expects `[pattern ...] template`"
                    ),
                    span,
                ));
            }
            let clause = self.compile_clause(&items[pos], &items[pos + 1], &literals)?;
            clauses.push(clause);
        } else {
            // Multi-clause form: (defmacro name (:literals [...])? ([pat ...] template) ...)
            for raw_clause in &items[pos..] {
                let Some(citems) = raw_clause.as_list() else {
                    return Err(CompileError::new(
                        "macro",
                        format!("expected `([pattern ...] template)` clause in `defmacro {name}`"),
                        raw_clause.span,
                    ));
                };
                if citems.len() != 2 || citems[0].as_vector().is_none() {
                    return Err(CompileError::new(
                        "macro",
                        format!(
                            "each clause in `defmacro {name}` must be `([pattern ...] template)`"
                        ),
                        raw_clause.span,
                    ));
                }
                let clause = self.compile_clause(&citems[0], &citems[1], &literals)?;
                clauses.push(clause);
            }
        }

        Ok(MacroDef {
            name: name.to_string(),
            clauses,
        })
    }

    fn compile_clause(
        &self,
        pat_vec: &SExpr,
        tmpl_sexpr: &SExpr,
        literals: &HashSet<String>,
    ) -> Result<MacroClause, CompileError> {
        let Some(pat_items) = pat_vec.as_vector() else {
            unreachable!("caller verified pattern vector");
        };
        let mut var_depths: HashMap<String, usize> = HashMap::new();
        let pattern = compile_seq_pattern(pat_items, true, literals, 0, &mut var_depths)?;
        let template = compile_template(tmpl_sexpr, &var_depths, 0)?;
        Ok(MacroClause { pattern, template })
    }

    fn expand_top_level(
        &mut self,
        form: SExpr,
        depth: usize,
        out: &mut Vec<SExpr>,
    ) -> Result<(), CompileError> {
        let Some(items) = form.as_list() else {
            out.push(form);
            return Ok(());
        };
        let Some(head) = items.first().and_then(SExpr::as_ident) else {
            out.push(form);
            return Ok(());
        };

        match head {
            "defmacro" => Err(CompileError::new(
                "macro",
                "macros cannot expand into `defmacro` definitions",
                form.span,
            )),
            "splice" => {
                let SExprKind::List(mut elems) = form.kind else {
                    unreachable!();
                };
                for sub in elems.drain(1..) {
                    self.expand_top_level(sub, depth, out)?;
                }
                Ok(())
            }
            "defn" => {
                if let Some(name) = items.get(1).and_then(SExpr::as_ident)
                    && self.macros.contains_key(name)
                {
                    return Err(CompileError::new(
                        "macro",
                        format!("`defn {name}` collides with macro `{name}`"),
                        items[1].span,
                    ));
                }
                let expanded = self.expand_defn(form)?;
                out.push(expanded);
                Ok(())
            }
            "defrecord" => {
                if let Some(name) = items.get(1).and_then(SExpr::as_ident)
                    && self.macros.contains_key(name)
                {
                    return Err(CompileError::new(
                        "macro",
                        format!("record constructor `{name}` collides with macro `{name}`"),
                        items[1].span,
                    ));
                }
                out.push(form);
                Ok(())
            }
            "deftype" => {
                // Verify variant constructor names do not collide with macros.
                let start = if items.get(2).and_then(SExpr::as_vector).is_some() {
                    3
                } else {
                    2
                };
                for variant in items.get(start..).unwrap_or(&[]) {
                    if let Some(vitems) = variant.as_list()
                        && let Some(vname) = vitems.first().and_then(SExpr::as_ident)
                        && self.macros.contains_key(vname)
                    {
                        return Err(CompileError::new(
                            "macro",
                            format!("variant constructor `{vname}` collides with macro `{vname}`"),
                            vitems[0].span,
                        ));
                    }
                }
                out.push(form);
                Ok(())
            }
            _ if self.macros.contains_key(head) => {
                let expanded = self.invoke_macro(head, &items[1..], form.span, depth)?;
                self.expand_top_level(expanded, depth + 1, out)
            }
            _ => {
                out.push(form);
                Ok(())
            }
        }
    }

    fn expand_defn(&mut self, form: SExpr) -> Result<SExpr, CompileError> {
        let span = form.span;
        let mark = form.mark;
        let SExprKind::List(mut items) = form.kind else {
            unreachable!();
        };
        if items.len() < 4 {
            return Ok(SExpr::with_mark(SExprKind::List(items), span, mark));
        }

        let mut locals = ScopeSet::new();
        if let Some(param_items) = items[2].as_vector() {
            collect_param_names(param_items, &mut locals);
        }

        let body_start = if items.get(3).and_then(SExpr::as_ident) == Some("->") {
            5
        } else {
            3
        };
        if body_start <= items.len() {
            for expr in &mut items[body_start..] {
                let taken =
                    std::mem::replace(expr, SExpr::new(SExprKind::Ident(String::new()), span));
                *expr = self.expand_expr(taken, &mut locals, 0)?;
            }
        }
        Ok(SExpr::with_mark(SExprKind::List(items), span, mark))
    }

    fn expand_expr(
        &mut self,
        expr: SExpr,
        locals: &mut ScopeSet<String>,
        depth: usize,
    ) -> Result<SExpr, CompileError> {
        let span = expr.span;
        let mark = expr.mark;
        let SExprKind::List(items) = expr.kind else {
            return Ok(expr);
        };
        let Some(head) = items.first().and_then(SExpr::as_ident).map(str::to_string) else {
            let mut expanded = Vec::with_capacity(items.len());
            for item in items {
                expanded.push(self.expand_expr(item, locals, depth)?);
            }
            return Ok(SExpr::with_mark(SExprKind::List(expanded), span, mark));
        };

        match head.as_str() {
            "defmacro" => Err(CompileError::new(
                "macro",
                "`defmacro` is only allowed at top level",
                span,
            )),
            "splice" => Err(CompileError::new(
                "macro",
                "`splice` is only allowed at top level",
                span,
            )),
            "let" => self.expand_let(items, span, mark, locals, depth),
            "letrec" => self.expand_letrec(items, span, mark, locals, depth),
            "fn" => self.expand_fn(items, span, mark, locals, depth),
            "match" => self.expand_match(items, span, mark, locals, depth),
            "as" => {
                let mut out = items;
                if out.len() >= 3 {
                    let target = std::mem::replace(
                        &mut out[2],
                        SExpr::new(SExprKind::Ident(String::new()), span),
                    );
                    out[2] = self.expand_expr(target, locals, depth)?;
                }
                Ok(SExpr::with_mark(SExprKind::List(out), span, mark))
            }
            "get" => {
                let mut out = items;
                if out.len() >= 2 {
                    let target = std::mem::replace(
                        &mut out[1],
                        SExpr::new(SExprKind::Ident(String::new()), span),
                    );
                    out[1] = self.expand_expr(target, locals, depth)?;
                }
                Ok(SExpr::with_mark(SExprKind::List(out), span, mark))
            }
            "if" | "do" | "and" | "or" | "tuple" | "array" => {
                let mut out = Vec::with_capacity(items.len());
                let mut iter = items.into_iter();
                out.push(iter.next().unwrap());
                for arg in iter {
                    out.push(self.expand_expr(arg, locals, depth)?);
                }
                Ok(SExpr::with_mark(SExprKind::List(out), span, mark))
            }
            _ if self.macros.contains_key(&head) && !locals.contains(&head) => {
                let expanded = self.invoke_macro(&head, &items[1..], span, depth)?;
                self.expand_expr(expanded, locals, depth + 1)
            }
            _ => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.expand_expr(item, locals, depth)?);
                }
                Ok(SExpr::with_mark(SExprKind::List(out), span, mark))
            }
        }
    }

    fn expand_let(
        &mut self,
        mut items: Vec<SExpr>,
        span: Span,
        mark: u32,
        locals: &mut ScopeSet<String>,
        depth: usize,
    ) -> Result<SExpr, CompileError> {
        let mut inner_locals = locals.enter();
        if let Some(bind_sexpr) = items.get_mut(1)
            && let SExprKind::Vector(bind_items) = &mut bind_sexpr.kind
        {
            let mut i = 0;
            while i < bind_items.len() {
                if matches!(bind_items[i].kind, SExprKind::Caret(_)) {
                    i += 1;
                }
                let name = bind_items
                    .get(i)
                    .and_then(SExpr::as_ident)
                    .map(str::to_string);
                if i + 1 < bind_items.len() {
                    let init = std::mem::replace(
                        &mut bind_items[i + 1],
                        SExpr::new(SExprKind::Ident(String::new()), span),
                    );
                    bind_items[i + 1] = self.expand_expr(init, &mut inner_locals, depth)?;
                }
                if let Some(n) = name {
                    inner_locals.insert(n);
                }
                i += 2;
            }
        }
        if items.len() > 2 {
            for expr in &mut items[2..] {
                let taken =
                    std::mem::replace(expr, SExpr::new(SExprKind::Ident(String::new()), span));
                *expr = self.expand_expr(taken, &mut inner_locals, depth)?;
            }
        }
        Ok(SExpr::with_mark(SExprKind::List(items), span, mark))
    }

    fn expand_letrec(
        &mut self,
        mut items: Vec<SExpr>,
        span: Span,
        mark: u32,
        locals: &mut ScopeSet<String>,
        depth: usize,
    ) -> Result<SExpr, CompileError> {
        let mut inner_locals = locals.enter();
        if let Some(bind_sexpr) = items.get(1)
            && let Some(bind_items) = bind_sexpr.as_vector()
        {
            let mut i = 0;
            while i < bind_items.len() {
                if matches!(bind_items[i].kind, SExprKind::Caret(_)) {
                    i += 1;
                }
                if let Some(n) = bind_items.get(i).and_then(SExpr::as_ident) {
                    inner_locals.insert(n.to_string());
                }
                i += 2;
            }
        }
        if let Some(bind_sexpr) = items.get_mut(1)
            && let SExprKind::Vector(bind_items) = &mut bind_sexpr.kind
        {
            let mut i = 0;
            while i < bind_items.len() {
                if matches!(bind_items[i].kind, SExprKind::Caret(_)) {
                    i += 1;
                }
                if i + 1 < bind_items.len() {
                    let init = std::mem::replace(
                        &mut bind_items[i + 1],
                        SExpr::new(SExprKind::Ident(String::new()), span),
                    );
                    bind_items[i + 1] = self.expand_expr(init, &mut inner_locals, depth)?;
                }
                i += 2;
            }
        }
        if items.len() > 2 {
            for expr in &mut items[2..] {
                let taken =
                    std::mem::replace(expr, SExpr::new(SExprKind::Ident(String::new()), span));
                *expr = self.expand_expr(taken, &mut inner_locals, depth)?;
            }
        }
        Ok(SExpr::with_mark(SExprKind::List(items), span, mark))
    }

    fn expand_fn(
        &mut self,
        mut items: Vec<SExpr>,
        span: Span,
        mark: u32,
        locals: &mut ScopeSet<String>,
        depth: usize,
    ) -> Result<SExpr, CompileError> {
        let mut inner_locals = locals.enter();
        if let Some(param_items) = items.get(1).and_then(SExpr::as_vector) {
            collect_param_names(param_items, &mut inner_locals);
        }
        let body_start = if items.get(2).and_then(SExpr::as_ident) == Some("->") {
            4
        } else {
            2
        };
        if body_start <= items.len() {
            for expr in &mut items[body_start..] {
                let taken =
                    std::mem::replace(expr, SExpr::new(SExprKind::Ident(String::new()), span));
                *expr = self.expand_expr(taken, &mut inner_locals, depth)?;
            }
        }
        Ok(SExpr::with_mark(SExprKind::List(items), span, mark))
    }

    fn expand_match(
        &mut self,
        mut items: Vec<SExpr>,
        span: Span,
        mark: u32,
        locals: &mut ScopeSet<String>,
        depth: usize,
    ) -> Result<SExpr, CompileError> {
        if items.len() >= 2 {
            let scrut = std::mem::replace(
                &mut items[1],
                SExpr::new(SExprKind::Ident(String::new()), span),
            );
            items[1] = self.expand_expr(scrut, locals, depth)?;
        }
        for arm in items.get_mut(2..).unwrap_or(&mut []) {
            if let SExprKind::Vector(arm_items) = &mut arm.kind
                && !arm_items.is_empty()
            {
                let mut arm_locals = locals.enter();
                collect_sexpr_pattern_binders(&arm_items[0], &mut arm_locals);
                for expr in &mut arm_items[1..] {
                    let taken =
                        std::mem::replace(expr, SExpr::new(SExprKind::Ident(String::new()), span));
                    *expr = self.expand_expr(taken, &mut arm_locals, depth)?;
                }
            }
        }
        Ok(SExpr::with_mark(SExprKind::List(items), span, mark))
    }

    fn invoke_macro(
        &mut self,
        name: &str,
        args: &[SExpr],
        call_span: Span,
        depth: usize,
    ) -> Result<SExpr, CompileError> {
        if depth >= MAX_EXPANSION_DEPTH {
            return Err(CompileError::new(
                "macro",
                format!(
                    "macro expansion exceeded maximum depth ({MAX_EXPANSION_DEPTH}) while expanding `{name}`"
                ),
                call_span,
            ));
        }

        let def = self.macros[name].clone();
        let input_vec = SExpr::new(SExprKind::Vector(args.to_vec()), call_span);

        for clause in &def.clauses {
            let mut env: HashMap<String, MatchVal> = HashMap::new();
            if match_pattern(&clause.pattern, &input_vec, &mut env) {
                let mark = self.fresh_mark();
                let mut indices = Vec::new();
                let mut expanded =
                    instantiate_template(&clause.template, &env, &mut indices, mark, call_span)?;
                let mut renames = ScopeMap::new();
                self.apply_hygiene(&mut expanded, mark, &mut renames);
                return Ok(expanded);
            }
        }

        Err(CompileError::new(
            "macro",
            format!(
                "no clause of macro `{name}` matched {} argument(s)",
                args.len()
            ),
            call_span,
        ))
    }

    fn apply_hygiene(
        &mut self,
        expr: &mut SExpr,
        mark: u32,
        renames: &mut ScopeMap<String, String>,
    ) {
        match &mut expr.kind {
            SExprKind::Ident(name) => {
                if expr.mark == mark
                    && let Some(new_name) = renames.get(name)
                {
                    *name = new_name.clone();
                }
            }
            SExprKind::Caret(_)
            | SExprKind::Int(_, _)
            | SExprKind::Float(_, _)
            | SExprKind::Char(_)
            | SExprKind::Str(_) => {}
            SExprKind::Vector(items) => {
                for item in items {
                    self.apply_hygiene(item, mark, renames);
                }
            }
            SExprKind::List(items) => {
                let head = items.first().and_then(SExpr::as_ident).map(str::to_string);
                match head.as_deref() {
                    Some("let" | "let-ghost") => {
                        let mut inner = renames.enter();
                        if let Some(bind_sexpr) = items.get_mut(1)
                            && let SExprKind::Vector(bind_items) = &mut bind_sexpr.kind
                        {
                            let mut i = 0;
                            while i < bind_items.len() {
                                if matches!(bind_items[i].kind, SExprKind::Caret(_)) {
                                    i += 1;
                                }
                                let binder_idx = i;
                                if i + 1 < bind_items.len() {
                                    self.apply_hygiene(&mut bind_items[i + 1], mark, &mut inner);
                                }
                                if let Some(b) = bind_items.get_mut(binder_idx) {
                                    self.maybe_rename_binder(b, mark, &mut inner);
                                }
                                i += 2;
                            }
                        }
                        for e in items.get_mut(2..).unwrap_or(&mut []) {
                            self.apply_hygiene(e, mark, &mut inner);
                        }
                    }
                    Some("letrec") => {
                        let mut inner = renames.enter();
                        if let Some(bind_sexpr) = items.get_mut(1)
                            && let SExprKind::Vector(bind_items) = &mut bind_sexpr.kind
                        {
                            // Pass 1: rename all template-introduced letrec binders
                            let mut i = 0;
                            while i < bind_items.len() {
                                while i < bind_items.len()
                                    && matches!(bind_items[i].kind, SExprKind::Caret(_))
                                {
                                    i += 1;
                                }
                                if let Some(b) = bind_items.get_mut(i) {
                                    self.maybe_rename_binder(b, mark, &mut inner);
                                }
                                i += 2;
                            }
                            // Pass 2: rewrite all RHS lambdas with all binders in scope
                            let mut i = 0;
                            while i < bind_items.len() {
                                while i < bind_items.len()
                                    && matches!(bind_items[i].kind, SExprKind::Caret(_))
                                {
                                    i += 1;
                                }
                                if i + 1 < bind_items.len() {
                                    self.apply_hygiene(&mut bind_items[i + 1], mark, &mut inner);
                                }
                                i += 2;
                            }
                        }
                        for e in items.get_mut(2..).unwrap_or(&mut []) {
                            self.apply_hygiene(e, mark, &mut inner);
                        }
                    }
                    Some("fn") => {
                        let mut inner = renames.enter();
                        if let Some(param_sexpr) = items.get_mut(1)
                            && let SExprKind::Vector(param_items) = &mut param_sexpr.kind
                        {
                            self.rename_param_vector(param_items, mark, &mut inner);
                        }
                        let body_start = if items.get(2).and_then(SExpr::as_ident) == Some("->") {
                            4
                        } else {
                            2
                        };
                        self.apply_hygiene_contracts_and_body(
                            items.get_mut(body_start..).unwrap_or(&mut []),
                            mark,
                            &mut inner,
                        );
                    }
                    Some("defn") => {
                        // Top-level defn name is never hygienically renamed; only params/contracts/body.
                        let mut inner = renames.enter();
                        let mut name_idx = 1;
                        while items
                            .get(name_idx)
                            .is_some_and(|s| matches!(s.kind, SExprKind::Caret(_)))
                        {
                            name_idx += 1;
                        }
                        let params_idx = name_idx + 1;
                        if let Some(param_sexpr) = items.get_mut(params_idx)
                            && let SExprKind::Vector(param_items) = &mut param_sexpr.kind
                        {
                            self.rename_param_vector(param_items, mark, &mut inner);
                        }
                        let body_start =
                            if items.get(params_idx + 1).and_then(SExpr::as_ident) == Some("->") {
                                params_idx + 3
                            } else {
                                params_idx + 1
                            };
                        self.apply_hygiene_contracts_and_body(
                            items.get_mut(body_start..).unwrap_or(&mut []),
                            mark,
                            &mut inner,
                        );
                    }
                    Some("defspec") => {
                        let mut inner = renames.enter();
                        if let Some(param_sexpr) = items.get_mut(2)
                            && let SExprKind::Vector(param_items) = &mut param_sexpr.kind
                        {
                            self.rename_param_vector(param_items, mark, &mut inner);
                        }
                        let body_start = if items.get(3).and_then(SExpr::as_ident) == Some("->") {
                            5
                        } else {
                            3
                        };
                        for e in items.get_mut(body_start..).unwrap_or(&mut []) {
                            self.apply_hygiene(e, mark, &mut inner);
                        }
                    }
                    Some("ghost") => {
                        for e in items.get_mut(1..).unwrap_or(&mut []) {
                            self.apply_hygiene(e, mark, renames);
                        }
                    }
                    Some("forall" | "exists") => {
                        let mut inner = renames.enter();
                        if let Some(bind_sexpr) = items.get_mut(1)
                            && let SExprKind::Vector(bind_items) = &mut bind_sexpr.kind
                        {
                            self.rename_param_vector(bind_items, mark, &mut inner);
                        }
                        for e in items.get_mut(2..).unwrap_or(&mut []) {
                            self.apply_hygiene(e, mark, &mut inner);
                        }
                    }
                    Some("match") => {
                        if let Some(scrut) = items.get_mut(1) {
                            self.apply_hygiene(scrut, mark, renames);
                        }
                        for arm in items.get_mut(2..).unwrap_or(&mut []) {
                            if let SExprKind::Vector(arm_items) = &mut arm.kind
                                && !arm_items.is_empty()
                            {
                                let mut arm_renames = renames.enter();
                                self.hygiene_pattern(&mut arm_items[0], mark, &mut arm_renames);
                                for e in &mut arm_items[1..] {
                                    self.apply_hygiene(e, mark, &mut arm_renames);
                                }
                            }
                        }
                    }
                    Some("as") => {
                        if let Some(e) = items.get_mut(2) {
                            self.apply_hygiene(e, mark, renames);
                        }
                    }
                    Some("get") => {
                        if let Some(target) = items.get_mut(1) {
                            self.apply_hygiene(target, mark, renames);
                        }
                    }
                    Some("defrecord") => {
                        for item in items.get_mut(2..).unwrap_or(&mut []) {
                            if let SExprKind::List(inv_items) = &mut item.kind
                                && inv_items.first().and_then(SExpr::as_ident) == Some("invariant")
                            {
                                for e in inv_items.get_mut(1..).unwrap_or(&mut []) {
                                    self.apply_hygiene(e, mark, renames);
                                }
                            }
                        }
                    }
                    Some("deftype") => {
                        for item in items.get_mut(2..).unwrap_or(&mut []) {
                            if let SExprKind::List(sub) = &mut item.kind {
                                if sub.first().and_then(SExpr::as_ident) == Some("invariant") {
                                    let mut inv_inner = renames.enter();
                                    let expr_start = if let Some(bvec) = sub.get_mut(1)
                                        && let SExprKind::Vector(bs) = &mut bvec.kind
                                    {
                                        for b in bs.iter_mut() {
                                            self.maybe_rename_binder(b, mark, &mut inv_inner);
                                        }
                                        2
                                    } else {
                                        1
                                    };
                                    for e in sub.get_mut(expr_start..).unwrap_or(&mut []) {
                                        self.apply_hygiene(e, mark, &mut inv_inner);
                                    }
                                } else {
                                    for vitem in sub.get_mut(1..).unwrap_or(&mut []) {
                                        if let SExprKind::List(inv_items) = &mut vitem.kind
                                            && inv_items.first().and_then(SExpr::as_ident)
                                                == Some("invariant")
                                        {
                                            let mut inv_inner = renames.enter();
                                            let expr_start = if let Some(bvec) =
                                                inv_items.get_mut(1)
                                                && let SExprKind::Vector(bs) = &mut bvec.kind
                                            {
                                                for b in bs.iter_mut() {
                                                    self.maybe_rename_binder(
                                                        b,
                                                        mark,
                                                        &mut inv_inner,
                                                    );
                                                }
                                                2
                                            } else {
                                                1
                                            };
                                            for e in
                                                inv_items.get_mut(expr_start..).unwrap_or(&mut [])
                                            {
                                                self.apply_hygiene(e, mark, &mut inv_inner);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Some("splice") => {
                        for sub in items.get_mut(1..).unwrap_or(&mut []) {
                            self.apply_hygiene(sub, mark, renames);
                        }
                    }
                    _ => {
                        for item in items {
                            self.apply_hygiene(item, mark, renames);
                        }
                    }
                }
            }
        }
    }

    fn apply_hygiene_contracts_and_body(
        &mut self,
        tail: &mut [SExpr],
        mark: u32,
        inner: &mut ScopeMap<String, String>,
    ) {
        let mut idx = 0;
        while idx < tail.len() {
            let head = tail[idx]
                .as_list()
                .and_then(|l| l.first())
                .and_then(SExpr::as_ident)
                .map(str::to_string);
            match head.as_deref() {
                Some("requires") => {
                    if let SExprKind::List(clause_items) = &mut tail[idx].kind {
                        for e in clause_items.get_mut(1..).unwrap_or(&mut []) {
                            self.apply_hygiene(e, mark, inner);
                        }
                    }
                    idx += 1;
                }
                Some("ensures") => {
                    if let SExprKind::List(clause_items) = &mut tail[idx].kind {
                        let mut ens_inner = inner.enter();
                        let expr_start = if let Some(bvec) = clause_items.get_mut(1)
                            && let SExprKind::Vector(binders) = &mut bvec.kind
                        {
                            for b in binders.iter_mut() {
                                self.maybe_rename_binder(b, mark, &mut ens_inner);
                            }
                            2
                        } else {
                            1
                        };
                        for e in clause_items.get_mut(expr_start..).unwrap_or(&mut []) {
                            self.apply_hygiene(e, mark, &mut ens_inner);
                        }
                    }
                    idx += 1;
                }
                _ => break,
            }
        }
        for e in &mut tail[idx..] {
            self.apply_hygiene(e, mark, inner);
        }
    }

    fn maybe_rename_binder(
        &mut self,
        node: &mut SExpr,
        mark: u32,
        renames: &mut ScopeMap<String, String>,
    ) {
        if node.mark == mark
            && let SExprKind::Ident(name) = &mut node.kind
            && name != "_"
        {
            let orig = name.clone();
            let renamed = self.fresh_hygienic_name(&orig);
            *name = renamed.clone();
            renames.insert(orig, renamed);
        }
    }

    fn rename_param_vector(
        &mut self,
        params: &mut [SExpr],
        mark: u32,
        renames: &mut ScopeMap<String, String>,
    ) {
        let mut i = 0;
        while i < params.len() {
            if matches!(params[i].kind, SExprKind::Caret(_)) {
                i += 1;
            }
            if let Some(p) = params.get_mut(i) {
                self.maybe_rename_binder(p, mark, renames);
            }
            i += 1;
        }
    }

    fn hygiene_pattern(
        &mut self,
        pat: &mut SExpr,
        mark: u32,
        renames: &mut ScopeMap<String, String>,
    ) {
        match &mut pat.kind {
            SExprKind::Ident(name) => {
                if pat.mark == mark && !matches!(name.as_str(), "_" | "true" | "false" | "nil") {
                    let orig = name.clone();
                    let renamed = self.fresh_hygienic_name(&orig);
                    *name = renamed.clone();
                    renames.insert(orig, renamed);
                }
            }
            SExprKind::List(items) => {
                // Head is `tuple` or constructor name; recurse into sub-patterns only.
                for sub in items.get_mut(1..).unwrap_or(&mut []) {
                    self.hygiene_pattern(sub, mark, renames);
                }
            }
            _ => {}
        }
    }
}

fn compile_seq_pattern(
    items: &[SExpr],
    is_vector: bool,
    literals: &HashSet<String>,
    depth: usize,
    var_depths: &mut HashMap<String, usize>,
) -> Result<MacroPat, CompileError> {
    let mut prefix = Vec::new();
    let mut repeat: Option<Box<MacroPat>> = None;
    let mut suffix = Vec::new();

    let mut i = 0;
    while i < items.len() {
        if items[i].as_ident() == Some("...") {
            return Err(CompileError::new(
                "macro",
                "unexpected `...` in macro pattern (must follow a sub-pattern)",
                items[i].span,
            ));
        }
        let is_rep = items.get(i + 1).and_then(SExpr::as_ident) == Some("...");
        if is_rep {
            if repeat.is_some() {
                return Err(CompileError::new(
                    "macro",
                    "at most one `...` repetition is allowed per pattern list or vector",
                    items[i + 1].span,
                ));
            }
            let pat = compile_pattern(&items[i], literals, depth + 1, var_depths)?;
            repeat = Some(Box::new(pat));
            i += 2;
        } else {
            let pat = compile_pattern(&items[i], literals, depth, var_depths)?;
            if repeat.is_some() {
                suffix.push(pat);
            } else {
                prefix.push(pat);
            }
            i += 1;
        }
    }

    Ok(MacroPat::Seq {
        is_vector,
        prefix,
        repeat,
        suffix,
    })
}

fn compile_pattern(
    sexpr: &SExpr,
    literals: &HashSet<String>,
    depth: usize,
    var_depths: &mut HashMap<String, usize>,
) -> Result<MacroPat, CompileError> {
    match &sexpr.kind {
        SExprKind::Int(v, w) => Ok(MacroPat::Int(*v, *w)),
        SExprKind::Float(v, w) => Ok(MacroPat::Float(*v, *w)),
        SExprKind::Char(c) => Ok(MacroPat::Char(*c)),
        SExprKind::Str(s) => Ok(MacroPat::Str(s.clone())),
        SExprKind::Ident(s) => {
            if s == "_" {
                Ok(MacroPat::Wildcard)
            } else if s == "..." {
                Err(CompileError::new(
                    "macro",
                    "unexpected `...` in macro pattern",
                    sexpr.span,
                ))
            } else if literals.contains(s) || matches!(s.as_str(), "true" | "false" | "nil") {
                Ok(MacroPat::LiteralIdent(s.clone()))
            } else {
                if var_depths.insert(s.clone(), depth).is_some() {
                    return Err(CompileError::new(
                        "macro",
                        format!("duplicate pattern variable `{s}` in macro clause"),
                        sexpr.span,
                    ));
                }
                Ok(MacroPat::Var(s.clone()))
            }
        }
        SExprKind::Caret(inner) => Ok(MacroPat::Caret(Box::new(compile_pattern(
            inner, literals, depth, var_depths,
        )?))),
        SExprKind::List(items) => compile_seq_pattern(items, false, literals, depth, var_depths),
        SExprKind::Vector(items) => compile_seq_pattern(items, true, literals, depth, var_depths),
    }
}

fn collect_pat_vars(pat: &MacroPat, out: &mut Vec<String>) {
    match pat {
        MacroPat::Var(v) => out.push(v.clone()),
        MacroPat::Caret(inner) => collect_pat_vars(inner, out),
        MacroPat::Seq {
            prefix,
            repeat,
            suffix,
            ..
        } => {
            for p in prefix {
                collect_pat_vars(p, out);
            }
            if let Some(r) = repeat {
                collect_pat_vars(r, out);
            }
            for p in suffix {
                collect_pat_vars(p, out);
            }
        }
        MacroPat::Wildcard
        | MacroPat::LiteralIdent(_)
        | MacroPat::Int(_, _)
        | MacroPat::Float(_, _)
        | MacroPat::Char(_)
        | MacroPat::Str(_) => {}
    }
}

fn match_pattern(pat: &MacroPat, input: &SExpr, env: &mut HashMap<String, MatchVal>) -> bool {
    match pat {
        MacroPat::Wildcard => true,
        MacroPat::LiteralIdent(lit) => input.as_ident() == Some(lit.as_str()),
        MacroPat::Var(name) => {
            env.insert(name.clone(), MatchVal::One(input.clone()));
            true
        }
        MacroPat::Int(v, w) => matches!(&input.kind, SExprKind::Int(iv, iw) if iv == v && iw == w),
        MacroPat::Float(v, w) => {
            matches!(&input.kind, SExprKind::Float(fv, fw) if fv.to_bits() == v.to_bits() && fw == w)
        }
        MacroPat::Char(c) => matches!(&input.kind, SExprKind::Char(ic) if ic == c),
        MacroPat::Str(s) => matches!(&input.kind, SExprKind::Str(is) if is == s),
        MacroPat::Caret(inner_pat) => match &input.kind {
            SExprKind::Caret(inner_in) => match_pattern(inner_pat, inner_in, env),
            _ => false,
        },
        MacroPat::Seq {
            is_vector,
            prefix,
            repeat,
            suffix,
        } => {
            let items = match (&input.kind, is_vector) {
                (SExprKind::Vector(v), true) => v.as_slice(),
                (SExprKind::List(l), false) => l.as_slice(),
                _ => return false,
            };
            match repeat {
                None => {
                    if items.len() != prefix.len() {
                        return false;
                    }
                    for (p, item) in prefix.iter().zip(items) {
                        if !match_pattern(p, item, env) {
                            return false;
                        }
                    }
                    true
                }
                Some(rep_pat) => {
                    let min_len = prefix.len() + suffix.len();
                    if items.len() < min_len {
                        return false;
                    }
                    for (p, item) in prefix.iter().zip(&items[..prefix.len()]) {
                        if !match_pattern(p, item, env) {
                            return false;
                        }
                    }
                    let mid_end = items.len() - suffix.len();
                    let middle = &items[prefix.len()..mid_end];
                    let mut rep_vars = Vec::new();
                    collect_pat_vars(rep_pat, &mut rep_vars);
                    let mut acc: HashMap<String, Vec<MatchVal>> = rep_vars
                        .iter()
                        .map(|v| (v.clone(), Vec::with_capacity(middle.len())))
                        .collect();

                    for item in middle {
                        let mut sub_env = HashMap::new();
                        if !match_pattern(rep_pat, item, &mut sub_env) {
                            return false;
                        }
                        for v in &rep_vars {
                            acc.get_mut(v).unwrap().push(sub_env.remove(v).unwrap());
                        }
                    }
                    for (v, vals) in acc {
                        env.insert(v, MatchVal::Rep(vals));
                    }

                    for (p, item) in suffix.iter().zip(&items[mid_end..]) {
                        if !match_pattern(p, item, env) {
                            return false;
                        }
                    }
                    true
                }
            }
        }
    }
}

fn compile_template(
    sexpr: &SExpr,
    var_depths: &HashMap<String, usize>,
    depth: usize,
) -> Result<MacroTmpl, CompileError> {
    match &sexpr.kind {
        SExprKind::Int(_, _) | SExprKind::Float(_, _) | SExprKind::Char(_) | SExprKind::Str(_) => {
            Ok(MacroTmpl::Atom(sexpr.kind.clone()))
        }
        SExprKind::Ident(s) => {
            if s == "..." {
                return Err(CompileError::new(
                    "macro",
                    "unexpected `...` in macro template",
                    sexpr.span,
                ));
            }
            if let Some(&var_depth) = var_depths.get(s) {
                if var_depth > depth {
                    return Err(CompileError::new(
                        "macro",
                        format!(
                            "pattern variable `{s}` is repeated at depth {var_depth} and must appear under `...` in template"
                        ),
                        sexpr.span,
                    ));
                }
                Ok(MacroTmpl::Var(s.clone(), var_depth))
            } else {
                Ok(MacroTmpl::Atom(SExprKind::Ident(s.clone())))
            }
        }
        SExprKind::Caret(inner) => Ok(MacroTmpl::Caret(Box::new(compile_template(
            inner, var_depths, depth,
        )?))),
        SExprKind::List(items) => compile_seq_template(items, false, var_depths, depth),
        SExprKind::Vector(items) => compile_seq_template(items, true, var_depths, depth),
    }
}

fn compile_seq_template(
    items: &[SExpr],
    is_vector: bool,
    var_depths: &HashMap<String, usize>,
    depth: usize,
) -> Result<MacroTmpl, CompileError> {
    let mut elems = Vec::new();
    let mut i = 0;
    while i < items.len() {
        if items[i].as_ident() == Some("...") {
            return Err(CompileError::new(
                "macro",
                "unexpected `...` in macro template (must follow a template element)",
                items[i].span,
            ));
        }
        let is_rep = items.get(i + 1).and_then(SExpr::as_ident) == Some("...");
        if is_rep {
            let inner = compile_template(&items[i], var_depths, depth + 1)?;
            let mut drivers = Vec::new();
            collect_tmpl_drivers(&inner, depth, &mut drivers);
            if drivers.is_empty() {
                return Err(CompileError::new(
                    "macro",
                    "`...` in macro template does not repeat any repeated pattern variable",
                    items[i + 1].span,
                ));
            }
            elems.push(TmplElem::Repeat(inner));
            i += 2;
        } else {
            let single = compile_template(&items[i], var_depths, depth)?;
            elems.push(TmplElem::Single(single));
            i += 1;
        }
    }
    Ok(MacroTmpl::Seq { is_vector, elems })
}

fn collect_tmpl_drivers(tmpl: &MacroTmpl, depth: usize, out: &mut Vec<(String, usize)>) {
    match tmpl {
        MacroTmpl::Var(name, var_depth) => {
            if *var_depth > depth && !out.iter().any(|(n, _)| n == name) {
                out.push((name.clone(), *var_depth));
            }
        }
        MacroTmpl::Caret(inner) => collect_tmpl_drivers(inner, depth, out),
        MacroTmpl::Seq { elems, .. } => {
            for elem in elems {
                match elem {
                    TmplElem::Single(t) | TmplElem::Repeat(t) => {
                        collect_tmpl_drivers(t, depth, out);
                    }
                }
            }
        }
        MacroTmpl::Atom(_) => {}
    }
}

fn lookup_match_val<'a>(val: &'a MatchVal, indices: &[usize]) -> &'a MatchVal {
    let mut cur = val;
    for &idx in indices {
        match cur {
            MatchVal::Rep(items) => cur = &items[idx],
            MatchVal::One(_) => unreachable!("repetition depth mismatch"),
        }
    }
    cur
}

fn instantiate_template(
    tmpl: &MacroTmpl,
    env: &HashMap<String, MatchVal>,
    indices: &mut Vec<usize>,
    mark: u32,
    call_span: Span,
) -> Result<SExpr, CompileError> {
    match tmpl {
        MacroTmpl::Atom(kind) => Ok(SExpr::with_mark(kind.clone(), call_span, mark)),
        MacroTmpl::Var(name, var_depth) => {
            let val = lookup_match_val(&env[name], &indices[..*var_depth]);
            match val {
                MatchVal::One(sexpr) => Ok(sexpr.clone()),
                MatchVal::Rep(_) => unreachable!("variable leaf must be MatchVal::One"),
            }
        }
        MacroTmpl::Caret(inner) => {
            let inst = instantiate_template(inner, env, indices, mark, call_span)?;
            Ok(SExpr::with_mark(
                SExprKind::Caret(Box::new(inst)),
                call_span,
                mark,
            ))
        }
        MacroTmpl::Seq { is_vector, elems } => {
            let mut out = Vec::new();
            for elem in elems {
                match elem {
                    TmplElem::Single(t) => {
                        out.push(instantiate_template(t, env, indices, mark, call_span)?);
                    }
                    TmplElem::Repeat(t) => {
                        let cur_depth = indices.len();
                        let mut drivers = Vec::new();
                        collect_tmpl_drivers(t, cur_depth, &mut drivers);
                        let mut expected_len: Option<usize> = None;
                        for (vname, _) in &drivers {
                            let val = lookup_match_val(&env[vname], indices);
                            let MatchVal::Rep(items) = val else {
                                unreachable!("driver variable must be MatchVal::Rep");
                            };
                            match expected_len {
                                None => expected_len = Some(items.len()),
                                Some(prev) if prev != items.len() => {
                                    return Err(CompileError::new(
                                        "macro",
                                        format!(
                                            "mismatched repetition lengths in macro template ({prev} vs {})",
                                            items.len()
                                        ),
                                        call_span,
                                    ));
                                }
                                Some(_) => {}
                            }
                        }
                        let len = expected_len.unwrap_or(0);
                        for idx in 0..len {
                            indices.push(idx);
                            let inst = instantiate_template(t, env, indices, mark, call_span)?;
                            out.push(inst);
                            indices.pop();
                        }
                    }
                }
            }
            let kind = if *is_vector {
                SExprKind::Vector(out)
            } else {
                SExprKind::List(out)
            };
            Ok(SExpr::with_mark(kind, call_span, mark))
        }
    }
}

fn collect_all_idents(expr: &SExpr, out: &mut HashSet<String>) {
    match &expr.kind {
        SExprKind::Ident(s) => {
            out.insert(s.clone());
        }
        SExprKind::Caret(inner) => collect_all_idents(inner, out),
        SExprKind::List(items) | SExprKind::Vector(items) => {
            for item in items {
                collect_all_idents(item, out);
            }
        }
        SExprKind::Int(_, _) | SExprKind::Float(_, _) | SExprKind::Char(_) | SExprKind::Str(_) => {}
    }
}

fn collect_param_names(params: &[SExpr], out: &mut ScopeSet<String>) {
    let mut i = 0;
    while i < params.len() {
        if matches!(params[i].kind, SExprKind::Caret(_)) {
            i += 1;
        }
        if let Some(name) = params.get(i).and_then(SExpr::as_ident) {
            out.insert(name.to_string());
        }
        i += 1;
    }
}

fn collect_sexpr_pattern_binders(pat: &SExpr, out: &mut ScopeSet<String>) {
    match &pat.kind {
        SExprKind::Ident(s) => {
            if !matches!(s.as_str(), "_" | "true" | "false" | "nil") {
                out.insert(s.clone());
            }
        }
        SExprKind::List(items) => {
            for sub in items.get(1..).unwrap_or(&[]) {
                collect_sexpr_pattern_binders(sub, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sexpr::{format_program, read};

    fn expand_str(src: &str) -> Result<String, CompileError> {
        let forms = read(src)?;
        let expanded = expand(&forms)?;
        Ok(format_program(&expanded))
    }

    #[test]
    fn expands_when_cond_and_threading_macros() {
        let src = r#"
            (defmacro when [c body ...]
              (if c (do body ...) nil))

            (defmacro cond
              :literals [else]
              ([] nil)
              ([else e] e)
              ([t e rest ...] (if t e (cond rest ...))))

            (defmacro ->
              ([x] x)
              ([x (f args ...) more ...] (-> (f x args ...) more ...))
              ([x f more ...] (-> (f x) more ...)))

            (defn main []
              (when true (print-i64 (-> 10 double (add 5))))
              (let [_ (cond (< 1 2) 10 else 20)] nil))
        "#;
        let out = expand_str(src).expect("expand");
        assert!(out.contains("(if true (do (print-i64 (add (double 10) 5))) nil)"));
        assert!(out.contains("(if (< 1 2) 10 20)"));
    }

    #[test]
    fn hygiene_renames_template_binders_without_capturing_caller() {
        let src = r#"
            (defmacro swap-check [a b]
              (let [tmp a]
                (and (= tmp a) (!= tmp b))))

            (defn main []
              (let [tmp 10]
                (assert (swap-check 20 tmp))))
        "#;
        let out = expand_str(src).expect("expand");
        assert!(
            out.contains("tmp__m1"),
            "expected hygienic rename in:\n{out}"
        );
        assert!(
            out.contains("(!= tmp__m1 tmp)"),
            "caller `tmp` must remain uncaptured in:\n{out}"
        );
    }

    #[test]
    fn hygiene_avoids_colliding_with_existing_user_idents() {
        let src = r#"
            (defmacro keep [x]
              (let [tmp 20] x))

            (defmacro unbox [bx extra]
              (match bx
                [(MkBox v) (+ v extra)]))

            (defmacro const-fn [val]
              (fn [x] val))

            (defn main []
              (let [tmp__m1 10
                    tmp__m2 11
                    v__m3 100
                    x__m4 42]
                (keep tmp__m1)
                (unbox (MkBox 1) v__m3)
                ((const-fn x__m4) 0)))
        "#;
        let out = expand_str(src).expect("expand");
        assert!(
            out.contains("(let [tmp__m3 20] tmp__m1)"),
            "template `tmp` must skip pre-existing `tmp__m1` and `tmp__m2`:\n{out}"
        );
        assert!(
            !out.contains("[(MkBox v__m3)"),
            "template pattern binder `v` must not collide with `v__m3`:\n{out}"
        );
        assert!(
            !out.contains("(fn [x__m4] x__m4)"),
            "template param `x` must not capture `x__m4`:\n{out}"
        );
    }

    #[test]
    fn nested_ellipses_and_middle_ellipsis_matching() {
        let src = r#"
            (defmacro matrix [[x ...] ...]
              (array (array x ...) ...))

            (defmacro wrap-ends [first mid ... last]
              (tuple first (array mid ...) last))

            (defn main []
              (let [_ (matrix [1 2] [3 4])
                    _ (wrap-ends 0 10 20 99)]
                nil))
        "#;
        let out = expand_str(src).expect("expand");
        assert!(
            out.contains("(array (array 1 2) (array 3 4))"),
            "got:\n{out}"
        );
        assert!(out.contains("(tuple 0 (array 10 20) 99)"), "got:\n{out}");
    }

    #[test]
    fn rejects_invalid_macro_definitions_and_expansions() {
        let cases = [
            ("(defmacro if [x] x)", "reserved name"),
            ("(defmacro + [x] x)", "collides with built-in"),
            (
                "(defmacro m [x] x) (defmacro m [y] y)",
                "duplicate macro definition",
            ),
            ("(defmacro m [x x] x)", "duplicate pattern variable"),
            (
                "(defmacro m [a ... b ...] a)",
                "at most one `...` repetition",
            ),
            ("(defmacro m [x ...] x)", "must appear under `...`"),
            (
                "(defmacro m [x] (x ...))",
                "does not repeat any repeated pattern variable",
            ),
            (
                "(defmacro pair-zip [[a ...] [b ...]] (array (tuple a b) ...)) (defn main [] (pair-zip [1 2] [3]))",
                "mismatched repetition lengths",
            ),
            (
                "(defmacro m [x] x) (defn main [] (m 1 2))",
                "no clause of macro `m` matched 2 argument(s)",
            ),
            (
                "(defmacro inf [x] (+ 1 (inf x))) (defn main [] (inf 0))",
                "exceeded maximum depth",
            ),
            (
                "(defn main [] (defmacro inner [x] x))",
                "`defmacro` is only allowed at top level",
            ),
            (
                "(defn main [] (splice 1 2))",
                "`splice` is only allowed at top level",
            ),
            (
                "(defmacro m [x] x) (defn m [x] x) (defn main [] nil)",
                "collides with macro",
            ),
        ];

        for (src, substr) in cases {
            let err = expand_str(src).unwrap_err();
            assert_eq!(err.stage, "macro", "src: {src}");
            assert!(
                err.message.contains(substr),
                "src: {src}\nexpected `{substr}` in `{}`",
                err.message
            );
        }
    }
}
