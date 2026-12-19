use std::collections::HashMap;

use crate::ast::{Defn, Expr, Pattern};
use crate::scope::ScopeSet;

/// Tarjan's SCC algorithm over top-level `defn` references, returning SCCs in
/// dependency order (callees before callers).
pub(super) fn compute_sccs(
    defn_order: &[String],
    defn_map: &HashMap<String, &Defn>,
) -> Vec<Vec<String>> {
    let mut deps: HashMap<String, Vec<String>> = HashMap::new();
    for name in defn_order {
        let defn = defn_map[name];
        let mut bound: ScopeSet<&str> = defn.params.iter().map(|p| p.name.as_str()).collect();
        let mut referenced = Vec::new();
        for e in &defn.body {
            collect_expr_refs(&e.node, &mut bound, defn_map, &mut referenced);
        }
        deps.insert(name.clone(), referenced);
    }
    tarjan_sccs(defn_order, &deps)
}

/// Index-based Tarjan SCC core over vertices `0..n` using caller-supplied
/// scratch buffers (zero heap allocations inside the DFS).
///
/// Assigns each vertex `v < n` an SCC id in `0..scc_count` in reverse
/// topological order (callees receive smaller SCC ids than callers) and returns
/// `scc_count`.
fn tarjan_assign_sccs_buf<F>(
    n: usize,
    has_edge: F,
    indices: &mut [Option<usize>],
    lowlink: &mut [usize],
    stack: &mut [usize],
    on_stack: &mut [bool],
    scc_of: &mut [usize],
) -> usize
where
    F: Fn(usize, usize) -> bool,
{
    struct Tarjan<'a, F> {
        n: usize,
        has_edge: F,
        index: usize,
        stack_len: usize,
        scc_count: usize,
        indices: &'a mut [Option<usize>],
        lowlink: &'a mut [usize],
        stack: &'a mut [usize],
        on_stack: &'a mut [bool],
        scc_of: &'a mut [usize],
    }

    impl<F: Fn(usize, usize) -> bool> Tarjan<'_, F> {
        fn strongconnect(&mut self, v: usize) {
            self.indices[v] = Some(self.index);
            self.lowlink[v] = self.index;
            self.index += 1;
            self.stack[self.stack_len] = v;
            self.stack_len += 1;
            self.on_stack[v] = true;

            let mut w = 0;
            while w < self.n {
                if (self.has_edge)(v, w) {
                    if self.indices[w].is_none() {
                        self.strongconnect(w);
                        if self.lowlink[w] < self.lowlink[v] {
                            self.lowlink[v] = self.lowlink[w];
                        }
                    } else if self.on_stack[w] {
                        let idx_w = self.indices[w].unwrap();
                        if idx_w < self.lowlink[v] {
                            self.lowlink[v] = idx_w;
                        }
                    }
                }
                w += 1;
            }

            if Some(self.lowlink[v]) == self.indices[v] {
                let scc_id = self.scc_count;
                self.scc_count += 1;
                while self.stack_len > 0 {
                    self.stack_len -= 1;
                    let w = self.stack[self.stack_len];
                    self.on_stack[w] = false;
                    self.scc_of[w] = scc_id;
                    if w == v {
                        break;
                    }
                }
            }
        }
    }

    let mut tarjan = Tarjan {
        n,
        has_edge,
        index: 0,
        stack_len: 0,
        scc_count: 0,
        indices,
        lowlink,
        stack,
        on_stack,
        scc_of,
    };

    let mut v = 0;
    while v < n {
        if tarjan.indices[v].is_none() {
            tarjan.strongconnect(v);
        }
        v += 1;
    }

    tarjan.scc_count
}

/// Tarjan's SCC algorithm over a named directed graph, returning SCCs in
/// reverse topological order (callees before callers).
pub(super) fn tarjan_sccs(
    order: &[String],
    deps: &HashMap<String, Vec<String>>,
) -> Vec<Vec<String>> {
    let n = order.len();
    if n == 0 {
        return Vec::new();
    }

    let mut name_to_idx: HashMap<&str, usize> = HashMap::with_capacity(n);
    for (idx, name) in order.iter().enumerate() {
        name_to_idx.insert(name.as_str(), idx);
    }

    // Build dense adjacency matrix for O(1) edge queries during Tarjan DFS.
    let mut adj = vec![false; n * n];
    for (u, name) in order.iter().enumerate() {
        if let Some(neighbors) = deps.get(name) {
            for nb in neighbors {
                if let Some(&v) = name_to_idx.get(nb.as_str()) {
                    adj[u * n + v] = true;
                }
            }
        }
    }

    let mut indices = vec![None; n];
    let mut lowlink = vec![0usize; n];
    let mut stack = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut scc_of = vec![0usize; n];

    let scc_count = tarjan_assign_sccs_buf(
        n,
        |u, v| adj[u * n + v],
        &mut indices,
        &mut lowlink,
        &mut stack,
        &mut on_stack,
        &mut scc_of,
    );

    let mut sccs: Vec<Vec<String>> = (0..scc_count).map(|_| Vec::new()).collect();
    for (v, name) in order.iter().enumerate() {
        sccs[scc_of[v]].push(name.clone());
    }
    sccs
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
    defn_map: &HashMap<String, &Defn>,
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
            if !bound.contains(name.as_str()) && defn_map.contains_key(name) && !out.contains(name)
            {
                out.push(name.clone());
            }
        }
        Expr::Tuple(elems) | Expr::Array(elems) => {
            for e in elems {
                collect_expr_refs(&e.node, bound, defn_map, out);
            }
        }
        Expr::FieldGet { target, .. } => {
            collect_expr_refs(&target.node, bound, defn_map, out);
        }
        Expr::Match { scrutinee, arms } => {
            collect_expr_refs(&scrutinee.node, bound, defn_map, out);
            for arm in arms {
                let mut arm_bound = bound.enter();
                collect_pattern_binders(&arm.pattern.node, &mut arm_bound);
                for e in &arm.body {
                    collect_expr_refs(&e.node, &mut arm_bound, defn_map, out);
                }
            }
        }
        Expr::Let { bindings, body } => {
            let mut local_bound = bound.enter();
            for b in bindings {
                collect_expr_refs(&b.value.node, &mut local_bound, defn_map, out);
                local_bound.insert(b.name.as_str());
            }
            for e in body {
                collect_expr_refs(&e.node, &mut local_bound, defn_map, out);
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
                for e in &b.body {
                    collect_expr_refs(&e.node, &mut fn_bound, defn_map, out);
                }
            }
            for e in body {
                collect_expr_refs(&e.node, &mut local_bound, defn_map, out);
            }
        }
        Expr::Fn { params, body, .. } => {
            let mut local_bound = bound.enter();
            for p in params {
                local_bound.insert(p.name.as_str());
            }
            for e in body {
                collect_expr_refs(&e.node, &mut local_bound, defn_map, out);
            }
        }
        Expr::If {
            cond,
            then_br,
            else_br,
        } => {
            collect_expr_refs(&cond.node, bound, defn_map, out);
            collect_expr_refs(&then_br.node, bound, defn_map, out);
            collect_expr_refs(&else_br.node, bound, defn_map, out);
        }
        Expr::Do(exprs) => {
            for e in exprs {
                collect_expr_refs(&e.node, bound, defn_map, out);
            }
        }
        Expr::As { expr, .. } => collect_expr_refs(&expr.node, bound, defn_map, out),
        Expr::Call { callee, args } => {
            collect_expr_refs(&callee.node, bound, defn_map, out);
            for a in args {
                collect_expr_refs(&a.node, bound, defn_map, out);
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    const MAX_N: usize = 4;

    #[kani::proof]
    #[kani::unwind(6)]
    fn verify_tarjan_scc_partition_and_topo() {
        let n: usize = kani::any();
        kani::assume(n <= MAX_N);

        let edges: [[bool; MAX_N]; MAX_N] = kani::any();
        let mut indices = [None; MAX_N];
        let mut lowlink = [0usize; MAX_N];
        let mut stack = [0usize; MAX_N];
        let mut on_stack = [false; MAX_N];
        let mut scc_of = [usize::MAX; MAX_N];

        let scc_count = tarjan_assign_sccs_buf(
            n,
            |u, v| edges[u][v],
            &mut indices,
            &mut lowlink,
            &mut stack,
            &mut on_stack,
            &mut scc_of,
        );

        assert!(scc_count <= n);
        if n == 0 {
            assert_eq!(scc_count, 0);
            return;
        }
        assert!(scc_count >= 1);

        // Every vertex gets a valid SCC id, and every SCC id in 0..scc_count is non-empty.
        let mut seen_scc = [false; MAX_N];
        let mut v = 0;
        while v < n {
            assert!(scc_of[v] < scc_count);
            seen_scc[scc_of[v]] = true;
            v += 1;
        }
        let mut c = 0;
        while c < scc_count {
            assert!(seen_scc[c]);
            c += 1;
        }

        // Compute transitive reachability via Floyd-Warshall over 0..n.
        let mut reach = [[false; MAX_N]; MAX_N];
        let mut u = 0;
        while u < n {
            reach[u][u] = true;
            let mut w = 0;
            while w < n {
                if edges[u][w] {
                    reach[u][w] = true;
                }
                w += 1;
            }
            u += 1;
        }
        let mut k = 0;
        while k < n {
            let mut i = 0;
            while i < n {
                let mut j = 0;
                while j < n {
                    if reach[i][k] && reach[k][j] {
                        reach[i][j] = true;
                    }
                    j += 1;
                }
                i += 1;
            }
            k += 1;
        }

        // 1. Exact SCC equivalence: same SCC iff mutually reachable.
        // 2. Exact reverse topological order: edge u -> v across SCCs implies scc_of[v] < scc_of[u].
        let mut has_nontrivial_cycle = false;
        let mut has_cross_edge = false;
        let mut i = 0;
        while i < n {
            let mut j = 0;
            while j < n {
                let mutually_reachable = reach[i][j] && reach[j][i];
                assert_eq!(scc_of[i] == scc_of[j], mutually_reachable);
                if i != j && mutually_reachable {
                    has_nontrivial_cycle = true;
                }
                if edges[i][j] && scc_of[i] != scc_of[j] {
                    has_cross_edge = true;
                    assert!(scc_of[j] < scc_of[i]);
                }
                j += 1;
            }
            i += 1;
        }

        kani::cover!(
            has_nontrivial_cycle,
            "graph contains multi-vertex SCC cycle"
        );
        kani::cover!(has_cross_edge, "graph contains cross-SCC dependency edge");
    }
}
