//! Rigorous, deterministic network science and epistemic analytics engine.
//!
//! Algorithms:
//! - Directed, confidence-weighted PageRank (parallel-edge dedup, dangling mass, L1 convergence)
//! - Deterministic multi-level Louvain community detection with exact Newman-Girvan modularity Q
//! - Exact Weakly Connected Components (WCC) and iterative Tarjan Strongly Connected Components (SCC)
//! - Brandes betweenness centrality (exact for N <= 1500, deterministic 128-pivot sampling above)
//! - Iterative Tarjan bridges and articulation points
//! - Watts-Strogatz local clustering, global average clustering, and exact triangle count
//! - Epistemic contradiction, causal cycle, supersession cycle, and calibration analyzer
//! - Sparse Ego BFS (zero O(V) alloc!) and Bidirectional BFS / Confidence-weighted Dijkstra shortest path

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

use crate::graph::{GraphPartition, INVALID_NODE_IDX};
use crate::schema::{ConflictStatus, EvidenceTier, Polarity, RecordStatus};

/// Build a deduplicated undirected weighted adjacency list from active epistemic edges.
/// Parallel edges collapse to the maximum confidence weight. Self-loops are kept only if `keep_self`.
pub(crate) fn build_active_undirected_adj(
    part: &GraphPartition,
    keep_self: bool,
) -> Vec<Vec<(u32, f64)>> {
    let n = part.nodes.len();
    let mut adj: Vec<FxHashMap<u32, f64>> = vec![FxHashMap::default(); n];
    for ei in 0..part.edges.len() {
        let u = part.edges.src[ei];
        let v = part.edges.dst[ei];
        if u == INVALID_NODE_IDX || v == INVALID_NODE_IDX {
            continue;
        }
        if !part.edges.flags[ei].is_active_epistemic() {
            continue;
        }
        if u == v && !keep_self {
            continue;
        }
        let w = (part.edges.confidence[ei] as f64).clamp(0.05, 1.0);
        adj[u as usize]
            .entry(v)
            .and_modify(|cur| *cur = cur.max(w))
            .or_insert(w);
        if u != v {
            adj[v as usize]
                .entry(u)
                .and_modify(|cur| *cur = cur.max(w))
                .or_insert(w);
        }
    }
    adj.into_iter()
        .map(|m| {
            let mut v: Vec<(u32, f64)> = m.into_iter().collect();
            v.sort_unstable_by_key(|&(nbr, _)| nbr);
            v
        })
        .collect()
}

/// Directed, confidence-weighted PageRank over active asserted edges.
/// Deduplicates parallel `(u, v)` edges by max confidence, redistributes dangling node mass,
/// and converges when L1 delta `< eps` (or `max_iter` reached). Sum is guaranteed `1.0 ± 1e-5`.
pub fn compute_pagerank(part: &GraphPartition, damping: f64, eps: f64, max_iter: usize) -> Vec<f32> {
    let n = part.nodes.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![1.0];
    }

    // Build deduplicated directed weighted outgoing edges.
    let mut out_maps: Vec<FxHashMap<u32, f64>> = vec![FxHashMap::default(); n];
    for ei in 0..part.edges.len() {
        let u = part.edges.src[ei];
        let v = part.edges.dst[ei];
        if u == INVALID_NODE_IDX || v == INVALID_NODE_IDX || u == v {
            continue;
        }
        let flags = part.edges.flags[ei];
        if !flags.is_active_epistemic() {
            continue;
        }
        let w = (part.edges.confidence[ei] as f64).clamp(0.05, 1.0);
        out_maps[u as usize]
            .entry(v)
            .and_modify(|cur| *cur = cur.max(w))
            .or_insert(w);
        if !flags.is_directed() {
            out_maps[v as usize]
                .entry(u)
                .and_modify(|cur| *cur = cur.max(w))
                .or_insert(w);
        }
    }

    let mut out_edges: Vec<Vec<(u32, f64)>> = Vec::with_capacity(n);
    let mut out_weight_sum = vec![0.0f64; n];
    for (u, m) in out_maps.into_iter().enumerate() {
        let sum: f64 = m.values().sum();
        out_weight_sum[u] = sum;
        let mut list: Vec<(u32, f64)> = m.into_iter().collect();
        list.sort_unstable_by_key(|&(v, _)| v);
        out_edges.push(list);
    }

    let inv_n = 1.0 / (n as f64);
    let mut rank = vec![inv_n; n];
    let mut next = vec![0.0f64; n];
    let base = (1.0 - damping) * inv_n;

    for _ in 0..max_iter {
        let mut dangling_mass = 0.0f64;
        for u in 0..n {
            if out_weight_sum[u] == 0.0 {
                dangling_mass += rank[u];
            }
        }
        let shared = base + damping * dangling_mass * inv_n;
        next.fill(shared);

        for u in 0..n {
            let wsum = out_weight_sum[u];
            if wsum == 0.0 {
                continue;
            }
            let contrib = damping * (rank[u] / wsum);
            for &(v, w) in &out_edges[u] {
                next[v as usize] += contrib * w;
            }
        }

        let mut l1 = 0.0f64;
        for i in 0..n {
            l1 += (next[i] - rank[i]).abs();
        }
        std::mem::swap(&mut rank, &mut next);
        if l1 < eps {
            break;
        }
    }

    let total: f64 = rank.iter().sum();
    let norm = if total > 0.0 { 1.0 / total } else { 0.0 };
    rank.into_iter().map(|r| (r * norm) as f32).collect()
}

/// Exact Newman-Girvan modularity `Q` on undirected weighted adjacency.
fn modularity(adj: &[Vec<(u32, f64)>], comm: &[u32], m2: f64) -> f64 {
    if m2 <= 0.0 {
        return 0.0;
    }
    let mut in_w: FxHashMap<u32, f64> = FxHashMap::default();
    let mut tot_w: FxHashMap<u32, f64> = FxHashMap::default();
    for (u, nbrs) in adj.iter().enumerate() {
        let cu = comm[u];
        let mut deg_u = 0.0;
        for &(v, w) in nbrs {
            deg_u += w;
            if comm[v as usize] == cu {
                *in_w.entry(cu).or_insert(0.0) += w;
            }
        }
        *tot_w.entry(cu).or_insert(0.0) += deg_u;
    }
    let mut q = 0.0f64;
    for (c, tot) in tot_w {
        let sum_in = in_w.get(&c).copied().unwrap_or(0.0);
        q += (sum_in / m2) - (tot / m2).powi(2);
    }
    q
}

/// Deterministic multi-level Louvain community detection.
/// Returns `(community_ids_0_to_c, modularity_q)`.
pub fn compute_louvain(part: &GraphPartition) -> (Vec<u32>, f64) {
    let n = part.nodes.len();
    if n == 0 {
        return (Vec::new(), 0.0);
    }
    let orig_adj = build_active_undirected_adj(part, false);
    let orig_m2: f64 = orig_adj
        .iter()
        .flat_map(|nbrs| nbrs.iter().map(|&(_, w)| w))
        .sum();
    if orig_m2 <= 0.0 {
        // Every isolated node is its own community.
        return ((0..n as u32).collect(), 0.0);
    }

    let mut cur_adj = orig_adj.clone();
    let mut cur_n = n;
    let mut node_to_cur: Vec<u32> = (0..n as u32).collect();

    for _level in 0..8 {
        let m2: f64 = cur_adj
            .iter()
            .flat_map(|nbrs| nbrs.iter().map(|&(_, w)| w))
            .sum();
        if m2 <= 0.0 {
            break;
        }
        let deg: Vec<f64> = cur_adj
            .iter()
            .map(|nbrs| nbrs.iter().map(|&(_, w)| w).sum())
            .collect();
        let mut comm: Vec<u32> = (0..cur_n as u32).collect();
        let mut comm_tot: Vec<f64> = deg.clone();

        let mut improved_level = false;
        let mut nbr_weights: FxHashMap<u32, f64> = FxHashMap::default();
        for _pass in 0..24 {
            let mut moved_any = false;
            for u in 0..cur_n {
                let cu = comm[u];
                let ku = deg[u];
                if ku <= 0.0 {
                    continue;
                }
                nbr_weights.clear();
                for &(v, w) in &cur_adj[u] {
                    if v as usize == u {
                        continue;
                    }
                    *nbr_weights.entry(comm[v as usize]).or_insert(0.0) += w;
                }

                // Remove u from its current community.
                comm_tot[cu as usize] -= ku;
                let k_u_in_cu = nbr_weights.get(&cu).copied().unwrap_or(0.0);

                let mut best_c = cu;
                let mut best_gain = 0.0f64;

                // Evaluate neighboring communities in deterministic sorted order.
                let mut cand: Vec<(u32, f64)> = nbr_weights.iter().map(|(&c, &w)| (c, w)).collect();
                cand.sort_unstable_by_key(|&(c, _)| c);
                for (c, k_u_in_c) in cand {
                    if c == cu {
                        continue;
                    }
                    let gain = (k_u_in_c - k_u_in_cu) - (ku * (comm_tot[c as usize] - comm_tot[cu as usize])) / m2;
                    if gain > best_gain + 1e-12 {
                        best_gain = gain;
                        best_c = c;
                    }
                }

                comm[u] = best_c;
                comm_tot[best_c as usize] += ku;
                if best_c != cu {
                    moved_any = true;
                    improved_level = true;
                }
            }
            if !moved_any {
                break;
            }
        }

        if !improved_level {
            break;
        }

        // Compress community IDs densely 0..k
        let mut remap: BTreeMap<u32, u32> = BTreeMap::new();
        let mut dense_comm = vec![0u32; cur_n];
        for (u, &c) in comm.iter().enumerate() {
            let next_id = remap.len() as u32;
            dense_comm[u] = *remap.entry(c).or_insert(next_id);
        }
        let next_n = remap.len();
        if next_n == cur_n {
            break;
        }
        for c in &mut node_to_cur {
            *c = dense_comm[*c as usize];
        }

        // Coarsen graph
        let mut coarse_maps: Vec<FxHashMap<u32, f64>> = vec![FxHashMap::default(); next_n];
        for u in 0..cur_n {
            let cu = dense_comm[u];
            for &(v, w) in &cur_adj[u] {
                let cv = dense_comm[v as usize];
                *coarse_maps[cu as usize].entry(cv).or_insert(0.0) += w;
            }
        }
        cur_adj = coarse_maps
            .into_iter()
            .map(|m| {
                let mut list: Vec<(u32, f64)> = m.into_iter().collect();
                list.sort_unstable_by_key(|&(v, _)| v);
                list
            })
            .collect();
        cur_n = next_n;
    }

    // Relabel communities canonically by descending member count, then smallest member idx.
    let mut members: FxHashMap<u32, (usize, usize)> = FxHashMap::default();
    for (idx, &c) in node_to_cur.iter().enumerate() {
        members
            .entry(c)
            .and_modify(|(cnt, min_i)| {
                *cnt += 1;
                *min_i = (*min_i).min(idx);
            })
            .or_insert((1, idx));
    }
    let mut order: Vec<(u32, usize, usize)> = members
        .into_iter()
        .map(|(c, (cnt, min_i))| (c, cnt, min_i))
        .collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.2.cmp(&b.2)));
    let mut final_remap: FxHashMap<u32, u32> = FxHashMap::default();
    for (new_id, (old_c, _, _)) in order.into_iter().enumerate() {
        final_remap.insert(old_c, new_id as u32);
    }
    for c in &mut node_to_cur {
        *c = final_remap[c];
    }

    let q = modularity(&orig_adj, &node_to_cur, orig_m2);
    (node_to_cur, q)
}

#[derive(Debug, Clone, Default)]
pub struct ComponentsReport {
    pub wcc_ids: Vec<u32>,
    pub wcc_count: usize,
    pub largest_wcc_size: usize,
    pub scc_count: usize,
    pub nontrivial_sccs: Vec<Vec<u32>>,
}

/// Exact WCC (BFS over active undirected edges) + iterative Tarjan SCC (over active directed edges).
pub fn compute_components(part: &GraphPartition) -> ComponentsReport {
    let n = part.nodes.len();
    if n == 0 {
        return ComponentsReport::default();
    }

    // WCC
    let mut wcc_ids = vec![u32::MAX; n];
    let mut wcc_count = 0u32;
    let mut largest_wcc_size = 0usize;
    let mut queue = VecDeque::new();
    for start in 0..n {
        if wcc_ids[start] != u32::MAX {
            continue;
        }
        let cid = wcc_count;
        wcc_count += 1;
        wcc_ids[start] = cid;
        queue.push_back(start as u32);
        let mut size = 0usize;
        while let Some(u) = queue.pop_front() {
            size += 1;
            let (out_n, out_e) = part.csr.out_neighbors(u);
            for (&v, &ei) in out_n.iter().zip(out_e.iter()) {
                if part.edges.flags[ei as usize].is_active() && wcc_ids[v as usize] == u32::MAX {
                    wcc_ids[v as usize] = cid;
                    queue.push_back(v);
                }
            }
            let (in_n, in_e) = part.csr.in_neighbors(u);
            for (&v, &ei) in in_n.iter().zip(in_e.iter()) {
                if part.edges.flags[ei as usize].is_active() && wcc_ids[v as usize] == u32::MAX {
                    wcc_ids[v as usize] = cid;
                    queue.push_back(v);
                }
            }
        }
        largest_wcc_size = largest_wcc_size.max(size);
    }

    // Iterative Tarjan SCC on active directed edges.
    let sccs = tarjan_scc(n, |u| {
        let (nbrs, eidxs) = part.csr.out_neighbors(u as u32);
        nbrs.iter()
            .zip(eidxs.iter())
            .filter_map(|(&v, &ei)| {
                let f = part.edges.flags[ei as usize];
                if f.is_active_epistemic() && f.is_directed() {
                    Some(v as usize)
                } else {
                    None
                }
            })
            .collect()
    });
    let scc_count = sccs.len();
    let nontrivial_sccs: Vec<Vec<u32>> = sccs.into_iter().filter(|c| c.len() >= 2).collect();

    ComponentsReport {
        wcc_ids,
        wcc_count: wcc_count as usize,
        largest_wcc_size,
        scc_count,
        nontrivial_sccs,
    }
}

/// Iterative Tarjan SCC algorithm (safe against stack overflow for arbitrary graph depth).
pub fn tarjan_scc<F>(n: usize, neighbors: F) -> Vec<Vec<u32>>
where
    F: Fn(usize) -> Vec<usize>,
{
    let mut index = 0u32;
    let mut indices = vec![u32::MAX; n];
    let mut lowlink = vec![0u32; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack: Vec<usize> = Vec::new();
    let mut sccs = Vec::new();
    // Call stack: (node, neighbor_list, next_pos)
    let mut call_stack: Vec<(usize, Vec<usize>, usize)> = Vec::new();

    for start in 0..n {
        if indices[start] != u32::MAX {
            continue;
        }
        indices[start] = index;
        lowlink[start] = index;
        index += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, neighbors(start), 0));

        while let Some((v, nbrs, pos)) = call_stack.last_mut() {
            let v = *v;
            if *pos < nbrs.len() {
                let w = nbrs[*pos];
                *pos += 1;
                if indices[w] == u32::MAX {
                    indices[w] = index;
                    lowlink[w] = index;
                    index += 1;
                    tarjan_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push((w, neighbors(w), 0));
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(indices[w]);
                }
            } else {
                call_stack.pop();
                if let Some(&(parent, _, _)) = call_stack.last() {
                    lowlink[parent] = lowlink[parent].min(lowlink[v]);
                }
                if lowlink[v] == indices[v] {
                    let mut comp = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        comp.push(w as u32);
                        if w == v {
                            break;
                        }
                    }
                    comp.sort_unstable();
                    sccs.push(comp);
                }
            }
        }
    }
    sccs
}

/// Brandes betweenness centrality (normalized to `[0, 1]`).
/// Exact for `N <= 1500`; deterministic strided 128-pivot sampling for `N > 1500`.
pub fn compute_betweenness(part: &GraphPartition) -> Vec<f32> {
    let n = part.nodes.len();
    if n <= 2 {
        return vec![0.0; n];
    }
    let adj = build_active_undirected_adj(part, false);
    let nbr_lists: Vec<Vec<u32>> = adj
        .into_iter()
        .map(|l| l.into_iter().map(|(v, _)| v).collect())
        .collect();

    let pivots: Vec<usize> = if n <= 1500 {
        (0..n).collect()
    } else {
        let k = 128usize;
        (0..k).map(|i| (i * n) / k).collect()
    };
    let scale = (n as f64) / (pivots.len() as f64);

    let brandes_source = |s: usize| -> Vec<f64> {
        let mut stack = Vec::with_capacity(n.min(256));
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut sigma = vec![0.0f64; n];
        let mut dist = vec![-1i32; n];
        let mut delta = vec![0.0f64; n];
        let mut queue = VecDeque::new();

        sigma[s] = 1.0;
        dist[s] = 0;
        queue.push_back(s);

        while let Some(v) = queue.pop_front() {
            stack.push(v);
            let dv = dist[v];
            for &w_u32 in &nbr_lists[v] {
                let w = w_u32 as usize;
                if dist[w] < 0 {
                    queue.push_back(w);
                    dist[w] = dv + 1;
                }
                if dist[w] == dv + 1 {
                    sigma[w] += sigma[v];
                    preds[w].push(v);
                }
            }
        }

        let mut local = vec![0.0f64; n];
        while let Some(w) = stack.pop() {
            let sw = sigma[w];
            if sw > 0.0 {
                let coeff = (1.0 + delta[w]) / sw;
                for &v in &preds[w] {
                    delta[v] += sigma[v] * coeff;
                }
            }
            if w != s {
                local[w] += delta[w];
            }
        }
        local
    };

    #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
    let bc: Vec<f64> = {
        use rayon::prelude::*;
        pivots
            .par_iter()
            .map(|&s| brandes_source(s))
            .reduce(
                || vec![0.0f64; n],
                |mut acc, local| {
                    for i in 0..n {
                        acc[i] += local[i];
                    }
                    acc
                },
            )
    };

    #[cfg(not(all(feature = "parallel", not(target_arch = "wasm32"))))]
    let bc: Vec<f64> = {
        let mut acc = vec![0.0f64; n];
        for &s in &pivots {
            let local = brandes_source(s);
            for i in 0..n {
                acc[i] += local[i];
            }
        }
        acc
    };

    // Undirected normalization: divide by (N-1)*(N-2), adjusting for sampling scale.
    let denom = ((n - 1) as f64) * ((n - 2) as f64);
    let factor = scale / denom;
    bc.into_iter()
        .map(|v| (v * factor).clamp(0.0, 1.0) as f32)
        .collect()
}

/// Exact iterative Tarjan DFS for articulation nodes and bridge edges on active undirected projection.
/// Handles parallel edges correctly (an edge with a parallel copy is never a bridge).
pub fn compute_bridges_and_articulations(part: &GraphPartition) -> (Vec<u32>, Vec<u32>) {
    let n = part.nodes.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }

    // Build multigraph adjacency storing `(neighbor, edge_idx)`.
    let mut adj: Vec<Vec<(usize, u32)>> = vec![Vec::new(); n];
    let mut pair_counts: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    for ei in 0..part.edges.len() {
        let u = part.edges.src[ei];
        let v = part.edges.dst[ei];
        if u == INVALID_NODE_IDX || v == INVALID_NODE_IDX || u == v {
            continue;
        }
        if !part.edges.flags[ei].is_active() {
            continue;
        }
        let key = if u < v { (u, v) } else { (v, u) };
        *pair_counts.entry(key).or_insert(0) += 1;
        adj[u as usize].push((v as usize, ei as u32));
        adj[v as usize].push((u as usize, ei as u32));
    }

    let mut disc = vec![u32::MAX; n];
    let mut low = vec![0u32; n];
    let mut is_art = vec![false; n];
    let mut bridges = Vec::new();
    let mut timer = 0u32;

    // Frame: (u, parent, parent_edge, next_adj_pos, child_count)
    let mut stack: Vec<(usize, usize, u32, usize, usize)> = Vec::new();
    for root in 0..n {
        if disc[root] != u32::MAX {
            continue;
        }
        disc[root] = timer;
        low[root] = timer;
        timer += 1;
        stack.push((root, usize::MAX, u32::MAX, 0, 0));

        while !stack.is_empty() {
            let last = stack.len() - 1;
            let (u, parent, parent_edge, pos, _) = stack[last];
            if pos < adj[u].len() {
                let (v, eidx) = adj[u][pos];
                stack[last].3 += 1;
                if eidx == parent_edge {
                    continue;
                }
                if disc[v] == u32::MAX {
                    disc[v] = timer;
                    low[v] = timer;
                    timer += 1;
                    stack[last].4 += 1;
                    stack.push((v, u, eidx, 0, 0));
                } else {
                    low[u] = low[u].min(disc[v]);
                }
            } else {
                let (_, _, pe, _, children) = stack.pop().unwrap();
                if parent == usize::MAX {
                    if children >= 2 {
                        is_art[u] = true;
                    }
                } else {
                    low[parent] = low[parent].min(low[u]);
                    let parent_is_root = stack.last().is_some_and(|f| f.1 == usize::MAX);
                    if !parent_is_root && low[u] >= disc[parent] {
                        is_art[parent] = true;
                    }
                    if low[u] > disc[parent] {
                        let key = if u < parent {
                            (u as u32, parent as u32)
                        } else {
                            (parent as u32, u as u32)
                        };
                        if pair_counts.get(&key).copied().unwrap_or(0) == 1 && pe != u32::MAX {
                            bridges.push(pe);
                        }
                    }
                }
            }
        }
    }

    let articulations: Vec<u32> = is_art
        .into_iter()
        .enumerate()
        .filter_map(|(i, f)| f.then_some(i as u32))
        .collect();
    bridges.sort_unstable();
    (articulations, bridges)
}

/// Watts-Strogatz local clustering coefficient per node, global average clustering, and exact triangle count.
pub fn compute_clustering(part: &GraphPartition) -> (Vec<f32>, f64, u64) {
    let n = part.nodes.len();
    if n < 3 {
        return (vec![0.0; n], 0.0, 0);
    }
    let adj_w = build_active_undirected_adj(part, false);
    let adj: Vec<Vec<u32>> = adj_w
        .into_iter()
        .map(|l| l.into_iter().map(|(v, _)| v).collect())
        .collect();

    let mut local = vec![0.0f32; n];
    let mut sum_cc = 0.0f64;
    let mut total_triangles_x3 = 0u64;

    for u in 0..n {
        let nu = &adj[u];
        let k = nu.len();
        if k < 2 {
            continue;
        }
        let mut links = 0u64;
        for &v in nu {
            // Sorted two-pointer intersection of adj[u] and adj[v].
            let nv = &adj[v as usize];
            let (mut i, mut j) = (0usize, 0usize);
            while i < nu.len() && j < nv.len() {
                match nu[i].cmp(&nv[j]) {
                    Ordering::Less => i += 1,
                    Ordering::Greater => j += 1,
                    Ordering::Equal => {
                        links += 1;
                        i += 1;
                        j += 1;
                    }
                }
            }
        }
        // Each triangle touching u is counted twice (u-v-w and u-w-v).
        let triangles_u = links / 2;
        total_triangles_x3 += triangles_u;
        let possible = (k * (k - 1)) / 2;
        let c = (triangles_u as f64) / (possible as f64);
        local[u] = c as f32;
        sum_cc += c;
    }

    let avg = sum_cc / (n as f64);
    (local, avg, total_triangles_x3 / 3)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EpistemicIssue {
    pub kind: String,
    pub severity: String, // "fail" | "warn" | "info"
    pub target_ids: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EpistemicReport {
    pub opposing_polarity_pairs: Vec<EpistemicIssue>,
    pub unflagged_contradicts: Vec<EpistemicIssue>,
    pub supersession_issues: Vec<EpistemicIssue>,
    pub causal_cycles: Vec<Vec<String>>,
    pub calibration_anomalies: Vec<EpistemicIssue>,
    /// Histogram over `[0.0-0.39, 0.40-0.69, 0.70-0.89, 0.90-1.00]`.
    pub confidence_bands: [usize; 4],
    pub evidence_tier_counts: BTreeMap<String, usize>,
    pub min_valid_from: Option<i32>,
    pub max_valid_from: Option<i32>,
    pub total_contradictions: usize,
}

pub fn analyze_epistemic(part: &GraphPartition) -> EpistemicReport {
    let mut rep = EpistemicReport::default();

    // Index active asserted/refuted edges by unordered/directed (src, rel, dst).
    type PolarityBuckets = FxHashMap<(u32, u32, u32), (Vec<u32>, Vec<u32>)>;
    let mut polarity_map: PolarityBuckets = FxHashMap::default();
    let mut open_conflict_pairs: FxHashSet<(String, String)> = FxHashSet::default();
    let mut open_conflict_refs: FxHashSet<String> = FxHashSet::default();

    for ci in 0..part.conflicts.len() {
        if part.conflicts.status[ci] == ConflictStatus::Open {
            let refs: Vec<String> = part.conflicts.refs[ci]
                .iter()
                .map(|&s| part.interner.resolve(s).to_string())
                .collect();
            for r in &refs {
                open_conflict_refs.insert(r.clone());
            }
            for i in 0..refs.len() {
                for j in (i + 1)..refs.len() {
                    let key = if refs[i] < refs[j] {
                        (refs[i].clone(), refs[j].clone())
                    } else {
                        (refs[j].clone(), refs[i].clone())
                    };
                    open_conflict_pairs.insert(key);
                }
            }
        }
    }

    // Build supersession next-edge map & causal/containment adjacency.
    let mut sup_next: Vec<Option<usize>> = vec![None; part.edges.len()];
    let mut causal_adj: Vec<Vec<usize>> = vec![Vec::new(); part.nodes.len()];

    for ei in 0..part.edges.len() {
        let flags = part.edges.flags[ei];
        let conf = part.edges.confidence[ei];
        let band = if conf < 0.40 {
            0
        } else if conf < 0.70 {
            1
        } else if conf < 0.90 {
            2
        } else {
            3
        };
        rep.confidence_bands[band] += 1;
        *rep.evidence_tier_counts
            .entry(part.edges.evidence_tier[ei].as_str().to_string())
            .or_insert(0) += 1;

        let vf = part.edges.valid_from[ei];
        if vf > 0 {
            rep.min_valid_from = Some(rep.min_valid_from.map_or(vf, |m| m.min(vf)));
            rep.max_valid_from = Some(rep.max_valid_from.map_or(vf, |m| m.max(vf)));
        }

        // Calibration check: user_assertion/inference scored >= 0.90
        let tier = part.edges.evidence_tier[ei];
        if matches!(tier, EvidenceTier::UserAssertion | EvidenceTier::Inference) && conf >= 0.90 {
            rep.calibration_anomalies.push(EpistemicIssue {
                kind: "confidence_miscalibration".to_string(),
                severity: "warn".to_string(),
                target_ids: vec![part.edge_id(ei as u32).to_string()],
                message: format!(
                    "Edge '{}' has confidence {:.2} with tier '{}'; reserve >= 0.90 for primary_empirical or tool_output.",
                    part.edge_id(ei as u32),
                    conf,
                    tier.as_str()
                ),
            });
        }

        // Supersession target check
        let sup_sym = part.edges.superseded_by[ei];
        if sup_sym.0 != 0 {
            if let Some(&target_idx) = part.edge_index.get(&sup_sym) {
                sup_next[ei] = Some(target_idx as usize);
            } else {
                rep.supersession_issues.push(EpistemicIssue {
                    kind: "dangling_superseded_by".to_string(),
                    severity: "warn".to_string(),
                    target_ids: vec![part.edge_id(ei as u32).to_string()],
                    message: format!(
                        "Edge '{}' references missing superseded_by target '{}'.",
                        part.edge_id(ei as u32),
                        part.interner.resolve(sup_sym)
                    ),
                });
            }
        }

        if !flags.is_active() {
            continue;
        }
        let u = part.edges.src[ei];
        let v = part.edges.dst[ei];
        if u == INVALID_NODE_IDX || v == INVALID_NODE_IDX {
            continue;
        }

        let key = if !flags.is_directed() && u > v {
            (v, part.edges.rel[ei].0, u)
        } else {
            (u, part.edges.rel[ei].0, v)
        };
        let entry = polarity_map.entry(key).or_default();
        if flags.polarity() == Polarity::Asserted {
            entry.0.push(ei as u32);
        } else {
            entry.1.push(ei as u32);
        }

        let rel = part.edge_rel(ei as u32);
        if rel == "contradicts" && !flags.is_refuted() {
            let su = part.node_id(u).to_string();
            let sv = part.node_id(v).to_string();
            let pair_key = if su < sv {
                (su.clone(), sv.clone())
            } else {
                (sv.clone(), su.clone())
            };
            let eid_str = part.edge_id(ei as u32).to_string();
            if !open_conflict_pairs.contains(&pair_key) && !open_conflict_refs.contains(&eid_str) {
                rep.unflagged_contradicts.push(EpistemicIssue {
                    kind: "unflagged_contradiction".to_string(),
                    severity: "warn".to_string(),
                    target_ids: vec![eid_str, su, sv],
                    message: format!(
                        "Active 'contradicts' edge '{}' has no corresponding open conflict record.",
                        part.edge_id(ei as u32)
                    ),
                });
            }
        }

        if flags.is_active_epistemic() && matches!(rel, "causes" | "part_of" | "supersedes") {
            causal_adj[u as usize].push(v as usize);
        }
    }

    // Node calibration checks + temporal bounds
    for ni in 0..part.nodes.len() {
        let conf = part.nodes.confidence[ni];
        let tier = part.nodes.evidence_tier[ni];
        let vf = part.nodes.valid_from[ni];
        if vf > 0 {
            rep.min_valid_from = Some(rep.min_valid_from.map_or(vf, |m| m.min(vf)));
            rep.max_valid_from = Some(rep.max_valid_from.map_or(vf, |m| m.max(vf)));
        }
        if matches!(tier, EvidenceTier::UserAssertion | EvidenceTier::Inference) && conf >= 0.90 {
            rep.calibration_anomalies.push(EpistemicIssue {
                kind: "confidence_miscalibration".to_string(),
                severity: "warn".to_string(),
                target_ids: vec![part.node_id(ni as u32).to_string()],
                message: format!(
                    "Node '{}' has confidence {:.2} with tier '{}'; reserve >= 0.90 for primary_empirical or tool_output.",
                    part.node_id(ni as u32),
                    conf,
                    tier.as_str()
                ),
            });
        }
    }

    // Opposing polarity pairs
    for ((u, rel_sym, v), (asserted, refuted)) in polarity_map {
        if !asserted.is_empty() && !refuted.is_empty() {
            let mut ids: Vec<String> = asserted
                .iter()
                .chain(refuted.iter())
                .map(|&ei| part.edge_id(ei).to_string())
                .collect();
            ids.sort();
            let rel_name = part.interner.resolve(crate::arena::SymId(rel_sym));
            rep.opposing_polarity_pairs.push(EpistemicIssue {
                kind: "opposing_polarity".to_string(),
                severity: "fail".to_string(),
                target_ids: ids,
                message: format!(
                    "Simultaneous active asserted and refuted '{rel_name}' edges between '{}' and '{}'.",
                    part.node_id(u),
                    part.node_id(v)
                ),
            });
        }
    }
    rep.opposing_polarity_pairs
        .sort_by(|a, b| a.target_ids.cmp(&b.target_ids));

    // Detect supersession cycles using 3-color DFS (iterative).
    let mut state = vec![0u8; part.edges.len()]; // 0=unvisited, 1=visiting, 2=done
    for start in 0..part.edges.len() {
        if state[start] != 0 || sup_next[start].is_none() {
            continue;
        }
        let mut chain = Vec::new();
        let mut cur = Some(start);
        while let Some(ei) = cur {
            if state[ei] == 1 {
                let pos = chain.iter().position(|&x| x == ei).unwrap_or(0);
                let cycle_ids: Vec<String> = chain[pos..]
                    .iter()
                    .map(|&x| part.edge_id(x as u32).to_string())
                    .collect();
                rep.supersession_issues.push(EpistemicIssue {
                    kind: "supersession_cycle".to_string(),
                    severity: "fail".to_string(),
                    target_ids: cycle_ids.clone(),
                    message: format!("Supersession cycle detected: {}", cycle_ids.join(" -> ")),
                });
                break;
            }
            if state[ei] == 2 {
                break;
            }
            state[ei] = 1;
            chain.push(ei);
            cur = sup_next[ei];
        }
        for ei in chain {
            state[ei] = 2;
        }
    }

    // Causal / containment cycles via iterative Tarjan SCC.
    let causal_sccs = tarjan_scc(part.nodes.len(), |u| causal_adj[u].clone());
    for comp in causal_sccs {
        if comp.len() >= 2 {
            let ids: Vec<String> = comp.into_iter().map(|i| part.node_id(i).to_string()).collect();
            rep.causal_cycles.push(ids);
        }
    }

    rep.total_contradictions =
        rep.opposing_polarity_pairs.len() + rep.unflagged_contradicts.len();
    rep
}

/// Complete cached network science report for a partition.
#[derive(Debug, Clone)]
pub struct GraphAnalytics {
    pub degree: Vec<u32>,
    pub active_degree: Vec<u32>,
    pub pagerank: Vec<f32>,
    pub betweenness: Vec<f32>,
    pub clustering: Vec<f32>,
    pub avg_clustering: f64,
    pub triangle_count: u64,
    pub community_ids: Vec<u32>,
    pub community_count: usize,
    pub modularity: f64,
    pub wcc_ids: Vec<u32>,
    pub wcc_count: usize,
    pub largest_wcc_size: usize,
    pub scc_count: usize,
    pub nontrivial_sccs: Vec<Vec<u32>>,
    pub articulation_nodes: Vec<u32>,
    pub bridge_edges: Vec<u32>,
    pub density: f64,
    pub epistemic: EpistemicReport,
}

pub fn compute_graph_analytics(part: &GraphPartition) -> GraphAnalytics {
    let n = part.nodes.len();
    let mut degree = vec![0u32; n];
    let mut active_degree = vec![0u32; n];
    let mut active_edges = 0usize;
    for ei in 0..part.edges.len() {
        let u = part.edges.src[ei];
        let v = part.edges.dst[ei];
        if u == INVALID_NODE_IDX || v == INVALID_NODE_IDX {
            continue;
        }
        degree[u as usize] += 1;
        degree[v as usize] += 1;
        if part.edges.flags[ei].is_active() {
            active_degree[u as usize] += 1;
            active_degree[v as usize] += 1;
            if u != v {
                active_edges += 1;
            }
        }
    }

    let pagerank = compute_pagerank(part, 0.85, 1e-6, 100);
    let (community_ids, modularity) = compute_louvain(part);
    let community_count = community_ids.iter().copied().max().map_or(0, |m| (m + 1) as usize);
    let comp = compute_components(part);
    let betweenness = compute_betweenness(part);
    let (articulation_nodes, bridge_edges) = compute_bridges_and_articulations(part);
    let (clustering, avg_clustering, triangle_count) = compute_clustering(part);
    let density = if n >= 2 {
        (active_edges as f64) / ((n as f64) * ((n - 1) as f64) / 2.0)
    } else {
        0.0
    };
    let epistemic = analyze_epistemic(part);

    GraphAnalytics {
        degree,
        active_degree,
        pagerank,
        betweenness,
        clustering,
        avg_clustering,
        triangle_count,
        community_ids,
        community_count,
        modularity,
        wcc_ids: comp.wcc_ids,
        wcc_count: comp.wcc_count,
        largest_wcc_size: comp.largest_wcc_size,
        scc_count: comp.scc_count,
        nontrivial_sccs: comp.nontrivial_sccs,
        articulation_nodes,
        bridge_edges,
        density,
        epistemic,
    }
}

// --- Sparse Ego Subgraph & Shortest Path ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TraversalDirection {
    #[default]
    Both,
    Out,
    In,
}

impl TraversalDirection {
    pub fn parse(s: Option<&str>) -> Self {
        match s {
            Some("out") => Self::Out,
            Some("in") => Self::In,
            _ => Self::Both,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EgoOptions {
    pub hops: u8,
    pub direction: TraversalDirection,
    pub include_inactive: bool,
    pub as_of: Option<i32>,
}

impl Default for EgoOptions {
    fn default() -> Self {
        Self {
            hops: 1,
            direction: TraversalDirection::Both,
            include_inactive: false,
            as_of: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EgoResult {
    pub found: bool,
    pub center: String,
    pub hops: u8,
    pub node_ids: Vec<String>,
    pub edge_ids: Vec<String>,
    pub distances: BTreeMap<String, u8>,
}

/// Sparse BFS ego extraction (zero O(V) scratch allocation!).
pub fn extract_ego(part: &GraphPartition, node_id: &str, opts: EgoOptions) -> EgoResult {
    let max_hops = opts.hops.clamp(1, 4);
    let Some(start) = part.node_idx(node_id) else {
        return EgoResult {
            found: false,
            center: node_id.to_string(),
            hops: max_hops,
            node_ids: Vec::new(),
            edge_ids: Vec::new(),
            distances: BTreeMap::new(),
        };
    };

    let mut visited: FxHashMap<u32, u8> = FxHashMap::default();
    visited.insert(start, 0);
    let mut queue = VecDeque::new();
    queue.push_back((start, 0u8));

    let edge_ok = |ei: u32| -> bool {
        let f = part.edges.flags[ei as usize];
        (opts.include_inactive || f.is_active()) && part.edge_visible_at(ei, opts.as_of)
    };

    while let Some((u, d)) = queue.pop_front() {
        if d >= max_hops {
            continue;
        }
        if matches!(opts.direction, TraversalDirection::Both | TraversalDirection::Out) {
            let (nbrs, eidxs) = part.csr.out_neighbors(u);
            for (&v, &ei) in nbrs.iter().zip(eidxs.iter()) {
                if edge_ok(ei) && part.node_visible_at(v, opts.as_of) && !visited.contains_key(&v) {
                    visited.insert(v, d + 1);
                    queue.push_back((v, d + 1));
                }
            }
        }
        if matches!(opts.direction, TraversalDirection::Both | TraversalDirection::In) {
            let (nbrs, eidxs) = part.csr.in_neighbors(u);
            for (&v, &ei) in nbrs.iter().zip(eidxs.iter()) {
                if edge_ok(ei) && part.node_visible_at(v, opts.as_of) && !visited.contains_key(&v) {
                    visited.insert(v, d + 1);
                    queue.push_back((v, d + 1));
                }
            }
        }
    }

    let mut edge_set: FxHashSet<u32> = FxHashSet::default();
    for &u in visited.keys() {
        if matches!(opts.direction, TraversalDirection::Both | TraversalDirection::Out) {
            let (nbrs, eidxs) = part.csr.out_neighbors(u);
            for (&v, &ei) in nbrs.iter().zip(eidxs.iter()) {
                if edge_ok(ei) && visited.contains_key(&v) {
                    edge_set.insert(ei);
                }
            }
        }
        if matches!(opts.direction, TraversalDirection::Both | TraversalDirection::In) {
            let (nbrs, eidxs) = part.csr.in_neighbors(u);
            for (&v, &ei) in nbrs.iter().zip(eidxs.iter()) {
                if edge_ok(ei) && visited.contains_key(&v) {
                    edge_set.insert(ei);
                }
            }
        }
    }

    let mut node_ids: Vec<String> = Vec::with_capacity(visited.len());
    let mut distances: BTreeMap<String, u8> = BTreeMap::new();
    for (nidx, dist) in visited {
        let id = part.node_id(nidx).to_string();
        distances.insert(id.clone(), dist);
        node_ids.push(id);
    }
    node_ids.sort();
    let mut edge_ids: Vec<String> = edge_set
        .into_iter()
        .map(|ei| part.edge_id(ei).to_string())
        .collect();
    edge_ids.sort();

    EgoResult {
        found: true,
        center: node_id.to_string(),
        hops: max_hops,
        node_ids,
        edge_ids,
        distances,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PathOptions {
    pub weighted: bool,
    pub directed: bool,
    pub include_inactive: bool,
    pub as_of: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathResult {
    pub found: bool,
    pub length: i64,
    pub weight_mode: String,
    pub joint_confidence: Option<f64>,
    pub node_ids: Vec<String>,
    pub edge_ids: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
struct HeapItem {
    cost: f64,
    node: u32,
}

impl Eq for HeapItem {}
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        other.cost.total_cmp(&self.cost).then_with(|| self.node.cmp(&other.node))
    }
}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Shortest path: Bidirectional BFS (unweighted) or Dijkstra minimizing `-ln(confidence)` (weighted).
pub fn find_shortest_path(
    part: &GraphPartition,
    src_id: &str,
    dst_id: &str,
    opts: PathOptions,
) -> PathResult {
    let mode_label = if opts.weighted { "confidence" } else { "unweighted" }.to_string();
    let not_found = || PathResult {
        found: false,
        length: -1,
        weight_mode: mode_label.clone(),
        joint_confidence: None,
        node_ids: Vec::new(),
        edge_ids: Vec::new(),
    };

    let (Some(src), Some(dst)) = (part.node_idx(src_id), part.node_idx(dst_id)) else {
        return not_found();
    };
    if !part.node_visible_at(src, opts.as_of) || !part.node_visible_at(dst, opts.as_of) {
        return not_found();
    }
    if src == dst {
        return PathResult {
            found: true,
            length: 0,
            weight_mode: mode_label,
            joint_confidence: Some(1.0),
            node_ids: vec![src_id.to_string()],
            edge_ids: Vec::new(),
        };
    }

    let edge_ok = |ei: u32| -> bool {
        let f = part.edges.flags[ei as usize];
        (opts.include_inactive || f.is_active()) && part.edge_visible_at(ei, opts.as_of)
    };

    if opts.weighted {
        // Dijkstra minimizing sum of -ln(max(confidence, 1e-6)) => maximizes product of confidences.
        let mut dist: FxHashMap<u32, f64> = FxHashMap::default();
        let mut parent: FxHashMap<u32, (u32, u32)> = FxHashMap::default();
        let mut heap = BinaryHeap::new();
        dist.insert(src, 0.0);
        heap.push(HeapItem { cost: 0.0, node: src });

        let mut reached = false;
        while let Some(HeapItem { cost, node: u }) = heap.pop() {
            if cost > dist.get(&u).copied().unwrap_or(f64::INFINITY) {
                continue;
            }
            if u == dst {
                reached = true;
                break;
            }
            let push_edges = |nbrs: &[u32], eidxs: &[u32], dist: &mut FxHashMap<u32, f64>, parent: &mut FxHashMap<u32, (u32, u32)>, heap: &mut BinaryHeap<HeapItem>| {
                for (&v, &ei) in nbrs.iter().zip(eidxs.iter()) {
                    if !edge_ok(ei) || !part.node_visible_at(v, opts.as_of) {
                        continue;
                    }
                    let c = (part.edges.confidence[ei as usize] as f64).clamp(1e-6, 1.0);
                    let w = -c.ln();
                    let next_cost = cost + w;
                    if next_cost + 1e-12 < dist.get(&v).copied().unwrap_or(f64::INFINITY) {
                        dist.insert(v, next_cost);
                        parent.insert(v, (u, ei));
                        heap.push(HeapItem { cost: next_cost, node: v });
                    }
                }
            };
            let (out_n, out_e) = part.csr.out_neighbors(u);
            push_edges(out_n, out_e, &mut dist, &mut parent, &mut heap);
            if !opts.directed {
                let (in_n, in_e) = part.csr.in_neighbors(u);
                push_edges(in_n, in_e, &mut dist, &mut parent, &mut heap);
            }
        }
        if !reached {
            return not_found();
        }
        let mut nodes = vec![part.node_id(dst).to_string()];
        let mut edges = Vec::new();
        let mut joint_conf = 1.0f64;
        let mut cur = dst;
        while cur != src {
            let &(prev, ei) = parent.get(&cur).unwrap();
            joint_conf *= (part.edges.confidence[ei as usize] as f64).clamp(0.0, 1.0);
            nodes.push(part.node_id(prev).to_string());
            edges.push(part.edge_id(ei).to_string());
            cur = prev;
        }
        nodes.reverse();
        edges.reverse();
        return PathResult {
            found: true,
            length: edges.len() as i64,
            weight_mode: mode_label,
            joint_confidence: Some((joint_conf * 10_000.0).round() / 10_000.0),
            node_ids: nodes,
            edge_ids: edges,
        };
    }

    // Bidirectional BFS (unweighted): visits O(sqrt(V)) on expander-like graphs.
    let mut fwd_parent: FxHashMap<u32, (u32, u32)> = FxHashMap::default();
    let mut bwd_parent: FxHashMap<u32, (u32, u32)> = FxHashMap::default();
    let mut fwd_seen: FxHashSet<u32> = FxHashSet::default();
    let mut bwd_seen: FxHashSet<u32> = FxHashSet::default();
    let mut fwd_q = VecDeque::new();
    let mut bwd_q = VecDeque::new();
    fwd_seen.insert(src);
    bwd_seen.insert(dst);
    fwd_q.push_back(src);
    bwd_q.push_back(dst);

    let mut meet: Option<u32> = None;

    while !fwd_q.is_empty() && !bwd_q.is_empty() && meet.is_none() {
        if fwd_q.len() <= bwd_q.len() {
            let level = fwd_q.len();
            for _ in 0..level {
                let u = fwd_q.pop_front().unwrap();
                let mut visit = |v: u32, ei: u32| {
                    if meet.is_some() || !edge_ok(ei) || !part.node_visible_at(v, opts.as_of) {
                        return;
                    }
                    if fwd_seen.insert(v) {
                        fwd_parent.insert(v, (u, ei));
                        if bwd_seen.contains(&v) {
                            meet = Some(v);
                            return;
                        }
                        fwd_q.push_back(v);
                    }
                };
                let (out_n, out_e) = part.csr.out_neighbors(u);
                for (&v, &ei) in out_n.iter().zip(out_e.iter()) {
                    visit(v, ei);
                }
                if !opts.directed {
                    let (in_n, in_e) = part.csr.in_neighbors(u);
                    for (&v, &ei) in in_n.iter().zip(in_e.iter()) {
                        visit(v, ei);
                    }
                }
                if meet.is_some() {
                    break;
                }
            }
        } else {
            let level = bwd_q.len();
            for _ in 0..level {
                let u = bwd_q.pop_front().unwrap();
                let mut visit = |v: u32, ei: u32| {
                    if meet.is_some() || !edge_ok(ei) || !part.node_visible_at(v, opts.as_of) {
                        return;
                    }
                    if bwd_seen.insert(v) {
                        bwd_parent.insert(v, (u, ei));
                        if fwd_seen.contains(&v) {
                            meet = Some(v);
                            return;
                        }
                        bwd_q.push_back(v);
                    }
                };
                let (in_n, in_e) = part.csr.in_neighbors(u);
                for (&v, &ei) in in_n.iter().zip(in_e.iter()) {
                    visit(v, ei);
                }
                if !opts.directed {
                    let (out_n, out_e) = part.csr.out_neighbors(u);
                    for (&v, &ei) in out_n.iter().zip(out_e.iter()) {
                        visit(v, ei);
                    }
                }
                if meet.is_some() {
                    break;
                }
            }
        }
    }

    let Some(mid) = meet else {
        return not_found();
    };

    // Reconstruct src -> mid
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut cur = mid;
    while cur != src {
        let &(prev, ei) = fwd_parent.get(&cur).unwrap();
        nodes.push(part.node_id(cur).to_string());
        edges.push(ei);
        cur = prev;
    }
    nodes.push(part.node_id(src).to_string());
    nodes.reverse();
    edges.reverse();

    // Reconstruct mid -> dst
    let mut cur = mid;
    while cur != dst {
        let &(next_node, ei) = bwd_parent.get(&cur).unwrap();
        nodes.push(part.node_id(next_node).to_string());
        edges.push(ei);
        cur = next_node;
    }

    let mut joint_conf = 1.0f64;
    let edge_ids: Vec<String> = edges
        .into_iter()
        .map(|ei| {
            joint_conf *= (part.edges.confidence[ei as usize] as f64).clamp(0.0, 1.0);
            part.edge_id(ei).to_string()
        })
        .collect();

    PathResult {
        found: true,
        length: edge_ids.len() as i64,
        weight_mode: mode_label,
        joint_confidence: Some((joint_conf * 10_000.0).round() / 10_000.0),
        node_ids: nodes,
        edge_ids,
    }
}

#[allow(dead_code)]
fn _record_status_used(_: RecordStatus) {}
