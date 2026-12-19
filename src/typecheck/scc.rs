use std::collections::{HashMap, HashSet};

use crate::ast::{DefSpec, Defn, Expr, Pattern};
use crate::scope::ScopeSet;

/// Tarjan's SCC algorithm over top-level `defn` references, returning SCCs in
/// dependency order (callees before callers).
#[cfg(test)]
pub(super) fn compute_sccs(
    defn_order: &[String],
    defn_map: &HashMap<String, &Defn>,
) -> Vec<Vec<String>> {
    compute_callable_sccs(defn_order, defn_map, &HashMap::new())
}

/// Tarjan's SCC algorithm over unified top-level `defn` + `defspec` references,
/// returning SCCs in dependency order (callees before callers).
pub(super) fn compute_callable_sccs(
    order: &[String],
    defn_map: &HashMap<String, &Defn>,
    spec_map: &HashMap<String, &DefSpec>,
) -> Vec<Vec<String>> {
    let known: HashSet<&str> = defn_map
        .keys()
        .chain(spec_map.keys())
        .map(String::as_str)
        .collect();
    let mut deps: HashMap<String, Vec<String>> = HashMap::new();
    for name in order {
        let mut referenced = Vec::new();
        if let Some(defn) = defn_map.get(name) {
            let mut bound: ScopeSet<&str> = defn.params.iter().map(|p| p.name.as_str()).collect();
            for req in &defn.contract.requires {
                collect_expr_refs(&req.node, &mut bound, &known, &mut referenced);
            }
            for ens in &defn.contract.ensures {
                let mut ens_bound = bound.enter();
                if let Some((rb, _)) = &ens.ret_binder {
                    ens_bound.insert(rb.as_str());
                }
                for e in &ens.exprs {
                    collect_expr_refs(&e.node, &mut ens_bound, &known, &mut referenced);
                }
            }
            for e in &defn.body {
                collect_expr_refs(&e.node, &mut bound, &known, &mut referenced);
            }
        } else if let Some(spec) = spec_map.get(name) {
            let mut bound: ScopeSet<&str> = spec.params.iter().map(|p| p.name.as_str()).collect();
            for e in &spec.body {
                collect_expr_refs(&e.node, &mut bound, &known, &mut referenced);
            }
        }
        deps.insert(name.clone(), referenced);
    }
    tarjan_sccs(order, &deps)
}

/// Tarjan's SCC algorithm over a named directed graph, returning SCCs in
/// reverse topological order (callees before callers).
pub(crate) fn tarjan_sccs(
    order: &[String],
    deps: &HashMap<String, Vec<String>>,
) -> Vec<Vec<String>> {
    struct Tarjan<'a> {
        deps: &'a HashMap<String, Vec<String>>,
        index: usize,
        indices: HashMap<String, usize>,
        lowlink: HashMap<String, usize>,
        stack: Vec<String>,
        on_stack: HashSet<String>,
        sccs: Vec<Vec<String>>,
    }

    impl<'a> Tarjan<'a> {
        fn strongconnect(&mut self, v: String) {
            self.indices.insert(v.clone(), self.index);
            self.lowlink.insert(v.clone(), self.index);
            self.index += 1;
            self.stack.push(v.clone());
            self.on_stack.insert(v.clone());

            if let Some(neighbors) = self.deps.get(&v) {
                for w in neighbors {
                    if !self.indices.contains_key(w) {
                        self.strongconnect(w.clone());
                        let low = self.lowlink[&v].min(self.lowlink[w]);
                        self.lowlink.insert(v.clone(), low);
                    } else if self.on_stack.contains(w) {
                        let low = self.lowlink[&v].min(self.indices[w]);
                        self.lowlink.insert(v.clone(), low);
                    }
                }
            }

            if self.lowlink[&v] == self.indices[&v] {
                let mut scc = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack.remove(&w);
                    let done = w == v;
                    scc.push(w);
                    if done {
                        break;
                    }
                }
                self.sccs.push(scc);
            }
        }
    }

    let mut tarjan = Tarjan {
        deps,
        index: 0,
        indices: HashMap::new(),
        lowlink: HashMap::new(),
        stack: Vec::new(),
        on_stack: HashSet::new(),
        sccs: Vec::new(),
    };

    for name in order {
        if !tarjan.indices.contains_key(name) {
            tarjan.strongconnect(name.clone());
        }
    }

    tarjan.sccs
}

fn collect_pattern_binders<'a>(pat: &'a Pattern, bound: &mut ScopeSet<&'a str>) {
    match pat {
        Pattern::Var(name) => {
            bound.insert(name.as_str());
        }
        Pattern::Tuple(subs) | Pattern::Ctor { args: subs, .. } => {
            for p in subs {
                collect_pattern_binders(&p.node, bound);
            }
        }
        Pattern::Wildcard
        | Pattern::IntLit(_, _)
        | Pattern::FloatLit(_, _)
        | Pattern::BoolLit(_)
        | Pattern::CharLit(_)
        | Pattern::StrLit(_)
        | Pattern::NilLit => {}
    }
}

fn collect_expr_refs<'a>(
    expr: &'a Expr,
    bound: &mut ScopeSet<&'a str>,
    known: &HashSet<&str>,
    out: &mut Vec<String>,
) {
    match expr {
        Expr::IntLit(_, _)
        | Expr::FloatLit(_, _)
        | Expr::BoolLit(_)
        | Expr::CharLit(_)
        | Expr::StrLit(_)
        | Expr::NilLit => {}
        Expr::Var(name) => {
            if !bound.contains(name.as_str())
                && known.contains(name.as_str())
                && !out.contains(name)
            {
                out.push(name.clone());
            }
        }
        Expr::Tuple(elems) | Expr::Array(elems) => {
            for e in elems {
                collect_expr_refs(&e.node, bound, known, out);
            }
        }
        Expr::FieldGet { target, .. } => {
            collect_expr_refs(&target.node, bound, known, out);
        }
        Expr::Match { scrutinee, arms } => {
            collect_expr_refs(&scrutinee.node, bound, known, out);
            for arm in arms {
                let mut arm_bound = bound.enter();
                collect_pattern_binders(&arm.pattern.node, &mut arm_bound);
                for e in &arm.body {
                    collect_expr_refs(&e.node, &mut arm_bound, known, out);
                }
            }
        }
        Expr::Let { bindings, body } | Expr::LetGhost { bindings, body } => {
            let mut local_bound = bound.enter();
            for b in bindings {
                collect_expr_refs(&b.value.node, &mut local_bound, known, out);
                local_bound.insert(b.name.as_str());
            }
            for e in body {
                collect_expr_refs(&e.node, &mut local_bound, known, out);
            }
        }
        Expr::LetRec { bindings, body } => {
            let mut local_bound = bound.enter();
            for b in bindings {
                local_bound.insert(b.name.as_str());
            }
            for b in bindings {
                let mut fn_bound = local_bound.enter();
                for p in &b.params {
                    fn_bound.insert(p.name.as_str());
                }
                for req in &b.contract.requires {
                    collect_expr_refs(&req.node, &mut fn_bound, known, out);
                }
                for ens in &b.contract.ensures {
                    let mut ens_bound = fn_bound.enter();
                    if let Some((rb, _)) = &ens.ret_binder {
                        ens_bound.insert(rb.as_str());
                    }
                    for e in &ens.exprs {
                        collect_expr_refs(&e.node, &mut ens_bound, known, out);
                    }
                }
                for e in &b.body {
                    collect_expr_refs(&e.node, &mut fn_bound, known, out);
                }
            }
            for e in body {
                collect_expr_refs(&e.node, &mut local_bound, known, out);
            }
        }
        Expr::Fn { params, body, .. } => {
            let mut local_bound = bound.enter();
            for p in params {
                local_bound.insert(p.name.as_str());
            }
            for e in body {
                collect_expr_refs(&e.node, &mut local_bound, known, out);
            }
        }
        Expr::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_expr_refs(&cond.node, bound, known, out);
            collect_expr_refs(&then_br.node, bound, known, out);
            collect_expr_refs(&else_br.node, bound, known, out);
        }
        Expr::Do(exprs) => {
            for e in exprs {
                collect_expr_refs(&e.node, bound, known, out);
            }
        }
        Expr::As { expr, .. } | Expr::Ghost(expr) => {
            collect_expr_refs(&expr.node, bound, known, out);
        }
        Expr::Call { callee, args } => {
            collect_expr_refs(&callee.node, bound, known, out);
            for a in args {
                collect_expr_refs(&a.node, bound, known, out);
            }
        }
        Expr::Implies { lhs, rhs } | Expr::Iff { lhs, rhs } => {
            collect_expr_refs(&lhs.node, bound, known, out);
            collect_expr_refs(&rhs.node, bound, known, out);
        }
        Expr::Forall { binders, body } | Expr::Exists { binders, body } => {
            let mut inner = bound.enter();
            for b in binders {
                inner.insert(b.name.as_str());
            }
            collect_expr_refs(&body.node, &mut inner, known, out);
        }
    }
}
