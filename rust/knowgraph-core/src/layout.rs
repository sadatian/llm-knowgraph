//! High-performance deterministic graph layouts on SoA integer indices (`Vec<[f32; 2]>`).
//!
//! Layouts:
//! - `force`: WCC-packed Barnes-Hut Fruchterman-Reingold (`sum_x/sum_y/mass`, golden-angle
//!   coincident-point jitter, hoisted node pool & DFS stack, community-seeded angles, `f32`,
//!   rayon-parallelized repulsion on native).
//! - `hierarchical`: True Sugiyama DAG layering over directed edges only (feedback-arc cycle
//!   reversal, longest-path layering, virtual dummy nodes, 6 barycenter crossing-minimization sweeps).
//! - `radial`: Centrality-ranked concentric rings ordered by `(community_id, neighbor_angle)`.
//! - `clustered`: Macro force layout on Louvain communities with local member packing.
//! - `catalog` & `combined`: Multi-partition Workspace Catalog & Combined Universe layouts.

use rustc_hash::{FxHashMap, FxHashSet};
use std::f32::consts::PI;

use crate::graph::{GraphPartition, INVALID_NODE_IDX};
use crate::science::GraphAnalytics;

const GOLDEN_ANGLE: f32 = 2.399_963_2; // pi * (3 - sqrt(5))
const BARNES_HUT_THRESHOLD: usize = 200;
const BARNES_HUT_THETA: f32 = 0.72;
const BARNES_HUT_MAX_DEPTH: usize = 32;

pub fn normalize_layout_name(raw: Option<&str>) -> &'static str {
    match raw.map(str::trim).unwrap_or("force") {
        "hierarchical" | "hier" | "dag" => "hierarchical",
        "radial" | "concentric" | "ring" => "radial",
        "clustered" | "community" | "communities" => "clustered",
        _ => "force",
    }
}

pub fn compute_layout(
    part: &GraphPartition,
    analytics: &GraphAnalytics,
    layout_name: &str,
) -> Vec<[f32; 2]> {
    let n = part.nodes.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![[0.0, 0.0]];
    }
    match normalize_layout_name(Some(layout_name)) {
        "hierarchical" => layout_with_component_packing(part, analytics, hierarchical_component),
        "radial" => radial_layout(part, analytics),
        "clustered" => clustered_layout(part, analytics),
        _ => layout_with_component_packing(part, analytics, force_component),
    }
}

/// Extract active, deduplicated `(local_u, local_v, directed)` edge lists per WCC and pack component boxes.
fn layout_with_component_packing<F>(
    part: &GraphPartition,
    analytics: &GraphAnalytics,
    layout_fn: F,
) -> Vec<[f32; 2]>
where
    F: Fn(&[u32], &[(u32, u32, bool)], &[u32]) -> Vec<[f32; 2]>,
{
    let n = part.nodes.len();
    let wcc_count = analytics.wcc_count.max(1);
    if wcc_count == 1 {
        let mut edges = Vec::new();
        let mut seen: FxHashSet<(u32, u32)> = FxHashSet::default();
        for ei in 0..part.edges.len() {
            let u = part.edges.src[ei];
            let v = part.edges.dst[ei];
            if u == INVALID_NODE_IDX || v == INVALID_NODE_IDX || u == v {
                continue;
            }
            let f = part.edges.flags[ei];
            if !f.is_active_epistemic() {
                continue;
            }
            let key = if f.is_directed() || u < v { (u, v) } else { (v, u) };
            if seen.insert(key) {
                edges.push((u, v, f.is_directed()));
            }
        }
        let nodes: Vec<u32> = (0..n as u32).collect();
        let mut pos = layout_fn(&nodes, &edges, &analytics.community_ids);
        fit_to_box(&mut pos, 1200.0, 820.0);
        return pos;
    }

    // Group global node indices by WCC.
    let mut comp_nodes: Vec<Vec<u32>> = vec![Vec::new(); wcc_count];
    for (idx, &cid) in analytics.wcc_ids.iter().enumerate() {
        comp_nodes[cid as usize].push(idx as u32);
    }
    let mut local_idx = vec![0u32; n];
    for list in &comp_nodes {
        for (li, &g) in list.iter().enumerate() {
            local_idx[g as usize] = li as u32;
        }
    }
    let mut comp_edges: Vec<Vec<(u32, u32, bool)>> = vec![Vec::new(); wcc_count];
    let mut seen: FxHashSet<(u32, u32)> = FxHashSet::default();
    for ei in 0..part.edges.len() {
        let u = part.edges.src[ei];
        let v = part.edges.dst[ei];
        if u == INVALID_NODE_IDX || v == INVALID_NODE_IDX || u == v {
            continue;
        }
        let f = part.edges.flags[ei];
        if !f.is_active_epistemic() {
            continue;
        }
        let cu = analytics.wcc_ids[u as usize] as usize;
        if cu != analytics.wcc_ids[v as usize] as usize {
            continue;
        }
        let key = if f.is_directed() || u < v { (u, v) } else { (v, u) };
        if seen.insert(key) {
            comp_edges[cu].push((local_idx[u as usize], local_idx[v as usize], f.is_directed()));
        }
    }

    // Order components descending by size for clean shelf packing.
    let mut order: Vec<usize> = (0..wcc_count).collect();
    order.sort_by(|&a, &b| comp_nodes[b].len().cmp(&comp_nodes[a].len()).then_with(|| a.cmp(&b)));

    struct BoxItem {
        comp_id: usize,
        coords: Vec<[f32; 2]>,
        w: f32,
        h: f32,
    }
    let mut boxes = Vec::with_capacity(wcc_count);
    let mut total_area = 0.0f32;
    for cid in order {
        let nodes = &comp_nodes[cid];
        let comms: Vec<u32> = nodes.iter().map(|&g| analytics.community_ids[g as usize]).collect();
        let mut coords = if nodes.len() == 1 {
            vec![[0.0, 0.0]]
        } else {
            layout_fn(nodes, &comp_edges[cid], &comms)
        };
        // Scale proportionally to sqrt(node_count) so small islands never distort giant component.
        let target_span = (nodes.len() as f32).sqrt() * 88.0;
        let (bw, bh) = normalize_span(&mut coords, target_span.max(54.0));
        let pad = 64.0;
        let w = bw + pad;
        let h = bh + pad;
        total_area += w * h;
        boxes.push(BoxItem {
            comp_id: cid,
            coords,
            w,
            h,
        });
    }

    let max_row_w = (total_area.sqrt() * 1.45).max(boxes[0].w);
    let mut out = vec![[0.0f32, 0.0f32]; n];
    let mut cursor_x = 0.0f32;
    let mut cursor_y = 0.0f32;
    let mut row_h = 0.0f32;
    for b in boxes {
        if cursor_x > 0.0 && cursor_x + b.w > max_row_w {
            cursor_x = 0.0;
            cursor_y += row_h;
            row_h = 0.0;
        }
        let ox = cursor_x + b.w * 0.5;
        let oy = cursor_y + b.h * 0.5;
        for (li, &g) in comp_nodes[b.comp_id].iter().enumerate() {
            out[g as usize] = [b.coords[li][0] + ox, b.coords[li][1] + oy];
        }
        cursor_x += b.w;
        row_h = row_h.max(b.h);
    }

    fit_to_box(&mut out, 1280.0, 880.0);
    out
}

fn normalize_span(pos: &mut [[f32; 2]], target: f32) -> (f32, f32) {
    if pos.is_empty() {
        return (0.0, 0.0);
    }
    if pos.len() == 1 {
        pos[0] = [0.0, 0.0];
        return (0.0, 0.0);
    }
    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    for &[x, y] in pos.iter() {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let sx = (max_x - min_x).max(1e-4);
    let sy = (max_y - min_y).max(1e-4);
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let scale = target / sx.max(sy);
    for p in pos.iter_mut() {
        p[0] = (p[0] - cx) * scale;
        p[1] = (p[1] - cy) * scale;
    }
    (sx * scale, sy * scale)
}

fn fit_to_box(pos: &mut [[f32; 2]], width: f32, height: f32) {
    if pos.is_empty() {
        return;
    }
    if pos.len() == 1 {
        pos[0] = [0.0, 0.0];
        return;
    }
    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    for &[x, y] in pos.iter() {
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }
    if !min_x.is_finite() {
        return;
    }
    let sx = (max_x - min_x).max(1e-4);
    let sy = (max_y - min_y).max(1e-4);
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let scale = (width / sx).min(height / sy);
    for p in pos.iter_mut() {
        let nx = (p[0] - cx) * scale;
        let ny = (p[1] - cy) * scale;
        p[0] = if nx.is_finite() { (nx * 10.0).round() / 10.0 } else { 0.0 };
        p[1] = if ny.is_finite() { (ny * 10.0).round() / 10.0 } else { 0.0 };
    }
}

// --- Fixed Barnes-Hut QuadTree (`sum_x`, `sum_y`, `mass`, reusable pool & stack) ---

#[derive(Clone, Copy)]
struct QuadNode {
    cx: f32,
    cy: f32,
    half_size: f32,
    mass: f32,
    sum_x: f32,
    sum_y: f32,
    /// Single body index if this leaf holds exactly 1 body; `u32::MAX` if empty or max-depth merged.
    body: u32,
    /// First child index (`[c, c+1, c+2, c+3]`), or `u32::MAX` if leaf.
    children: u32,
}

impl QuadNode {
    #[inline]
    fn new(cx: f32, cy: f32, half_size: f32) -> Self {
        Self {
            cx,
            cy,
            half_size,
            mass: 0.0,
            sum_x: 0.0,
            sum_y: 0.0,
            body: u32::MAX,
            children: u32::MAX,
        }
    }

    #[inline]
    fn quadrant(&self, x: f32, y: f32) -> usize {
        (usize::from(y >= self.cy) << 1) | usize::from(x >= self.cx)
    }
}

struct QuadTree {
    nodes: Vec<QuadNode>,
}

impl QuadTree {
    fn new(cap: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(cap * 2 + 16),
        }
    }

    fn rebuild(&mut self, pos: &[[f32; 2]]) {
        self.nodes.clear();
        let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
        for &[x, y] in pos {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        let span = (max_x - min_x).max(max_y - min_y).max(1.0);
        let half = span * 0.5 + 1.0;
        let cx = (min_x + max_x) * 0.5;
        let cy = (min_y + max_y) * 0.5;
        self.nodes.push(QuadNode::new(cx, cy, half));
        for (i, &[x, y]) in pos.iter().enumerate() {
            self.insert(0, i as u32, x, y, pos, 0);
        }
    }

    fn ensure_children(&mut self, idx: usize) -> u32 {
        if self.nodes[idx].children != u32::MAX {
            return self.nodes[idx].children;
        }
        let cx = self.nodes[idx].cx;
        let cy = self.nodes[idx].cy;
        let q = self.nodes[idx].half_size * 0.5;
        let base = self.nodes.len() as u32;
        self.nodes.push(QuadNode::new(cx - q, cy - q, q));
        self.nodes.push(QuadNode::new(cx + q, cy - q, q));
        self.nodes.push(QuadNode::new(cx - q, cy + q, q));
        self.nodes.push(QuadNode::new(cx + q, cy + q, q));
        self.nodes[idx].children = base;
        base
    }

    fn insert(&mut self, idx: usize, body: u32, x: f32, y: f32, pos: &[[f32; 2]], depth: usize) {
        self.nodes[idx].sum_x += x;
        self.nodes[idx].sum_y += y;
        self.nodes[idx].mass += 1.0;

        if self.nodes[idx].children != u32::MAX {
            let q = self.nodes[idx].quadrant(x, y);
            let child = (self.nodes[idx].children as usize) + q;
            self.insert(child, body, x, y, pos, depth + 1);
            return;
        }

        let existing = self.nodes[idx].body;
        if existing == u32::MAX && self.nodes[idx].mass == 1.0 {
            self.nodes[idx].body = body;
            return;
        }

        if depth >= BARNES_HUT_MAX_DEPTH {
            // Coincident bucket: keep mass/sum aggregated without further subdivision.
            self.nodes[idx].body = u32::MAX;
            return;
        }

        let base = self.ensure_children(idx) as usize;
        if existing != u32::MAX {
            self.nodes[idx].body = u32::MAX;
            let [ex, ey] = pos[existing as usize];
            let eq = self.nodes[idx].quadrant(ex, ey);
            self.insert(base + eq, existing, ex, ey, pos, depth + 1);
        }
        let nq = self.nodes[idx].quadrant(x, y);
        self.insert(base + nq, body, x, y, pos, depth + 1);
    }

    #[inline]
    fn repulsion(&self, target: u32, x: f32, y: f32, k2: f32, stack: &mut Vec<usize>) -> (f32, f32) {
        let theta_sq = BARNES_HUT_THETA * BARNES_HUT_THETA;
        let mut fx = 0.0f32;
        let mut fy = 0.0f32;
        stack.clear();
        stack.push(0);

        while let Some(ni) = stack.pop() {
            let node = self.nodes[ni];
            if node.mass == 0.0 {
                continue;
            }
            if node.children == u32::MAX && node.body == target {
                continue;
            }
            let inv_m = 1.0 / node.mass;
            let com_x = node.sum_x * inv_m;
            let com_y = node.sum_y * inv_m;
            let dx = x - com_x;
            let dy = y - com_y;
            let raw_sq = dx * dx + dy * dy;
            let size = node.half_size * 2.0;

            if node.children == u32::MAX || size * size < theta_sq * raw_sq {
                // Exclude self mass when inside a max-depth coincident bucket (`mass >= 2`).
                let eff_mass = if node.children == u32::MAX && node.body == u32::MAX && raw_sq < 1e-6 {
                    (node.mass - 1.0).max(0.0)
                } else {
                    node.mass
                };
                if eff_mass <= 0.0 {
                    continue;
                }
                if raw_sq < 1e-8 {
                    // Deterministic golden-angle separation prevents coincident points sticking forever.
                    let angle = (target as f32) * GOLDEN_ANGLE;
                    let push = k2 * eff_mass * 0.2;
                    fx += angle.cos() * push;
                    fy += angle.sin() * push;
                } else {
                    let dist_sq = raw_sq.max(1e-2);
                    let factor = (k2 * eff_mass) / dist_sq;
                    fx += dx * factor;
                    fy += dy * factor;
                }
            } else {
                let base = node.children as usize;
                for c in 0..4 {
                    if self.nodes[base + c].mass > 0.0 {
                        stack.push(base + c);
                    }
                }
            }
        }
        (fx, fy)
    }
}

fn force_component(_nodes: &[u32], edges: &[(u32, u32, bool)], comms: &[u32]) -> Vec<[f32; 2]> {
    let n = comms.len();
    if n <= 1 {
        return vec![[0.0, 0.0]; n];
    }

    // Seed initial angles grouped by community for faster, cleaner convergence.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| (comms[i], i));
    let mut pos = vec![[0.0f32, 0.0f32]; n];
    let r_init = (42.0 * (n as f32).sqrt()).max(110.0);
    for (rank, &i) in order.iter().enumerate() {
        let angle = (2.0 * PI * (rank as f32)) / (n as f32);
        let jitter = ((i as f32) * GOLDEN_ANGLE).sin() * 2.5;
        pos[i] = [angle.cos() * (r_init + jitter), angle.sin() * (r_init + jitter)];
    }

    let area = (420.0f32 * 420.0).max((n as f32) * 16_000.0);
    let k = (area / (n as f32)).sqrt();
    let k2 = k * k;
    let gravity = 0.04 * (k / 100.0).max(0.5);
    let iterations = if n <= 500 {
        90
    } else if n <= 5_000 {
        70
    } else {
        50
    };
    let mut temp = area.sqrt() * 0.14;
    let cool = (0.015f32).powf(1.0 / (iterations as f32)); // converges smoothly down to 1.5% temp
    let use_bh = n > BARNES_HUT_THRESHOLD;

    let mut disp = vec![[0.0f32, 0.0f32]; n];
    let mut tree = if use_bh { QuadTree::new(n) } else { QuadTree::new(0) };

    for _iter in 0..iterations {
        disp.fill([0.0, 0.0]);

        if use_bh {
            tree.rebuild(&pos);
            #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
            {
                use rayon::prelude::*;
                let pos_ref = &pos;
                let tree_ref = &tree;
                disp.par_chunks_mut(128).enumerate().for_each(|(chunk_idx, chunk)| {
                    let mut stack = Vec::with_capacity(64);
                    let base = chunk_idx * 128;
                    for (off, d) in chunk.iter_mut().enumerate() {
                        let i = base + off;
                        let [xi, yi] = pos_ref[i];
                        let (fx, fy) = tree_ref.repulsion(i as u32, xi, yi, k2, &mut stack);
                        d[0] = fx;
                        d[1] = fy;
                    }
                });
            }
            #[cfg(not(all(feature = "parallel", not(target_arch = "wasm32"))))]
            {
                let mut stack = Vec::with_capacity(64);
                for i in 0..n {
                    let [xi, yi] = pos[i];
                    let (fx, fy) = tree.repulsion(i as u32, xi, yi, k2, &mut stack);
                    disp[i][0] = fx;
                    disp[i][1] = fy;
                }
            }
        } else {
            for i in 0..n {
                let [xi, yi] = pos[i];
                for j in (i + 1)..n {
                    let dx = xi - pos[j][0];
                    let dy = yi - pos[j][1];
                    let raw_sq = dx * dx + dy * dy;
                    let (fx, fy) = if raw_sq < 1e-8 {
                        let angle = ((i + j) as f32) * GOLDEN_ANGLE;
                        (angle.cos() * k2 * 0.25, angle.sin() * k2 * 0.25)
                    } else {
                        let factor = k2 / raw_sq.max(1e-2);
                        (dx * factor, dy * factor)
                    };
                    disp[i][0] += fx;
                    disp[i][1] += fy;
                    disp[j][0] -= fx;
                    disp[j][1] -= fy;
                }
            }
        }

        // Edge spring attraction (simplified: (dx / dist) * (dist^2 / k) == dx * dist / k)
        for &(u, v, _) in edges {
            let ui = u as usize;
            let vi = v as usize;
            let dx = pos[ui][0] - pos[vi][0];
            let dy = pos[ui][1] - pos[vi][1];
            let dist = (dx * dx + dy * dy).sqrt().max(1e-3);
            let factor = dist / k;
            let fx = dx * factor;
            let fy = dy * factor;
            disp[ui][0] -= fx;
            disp[ui][1] -= fy;
            disp[vi][0] += fx;
            disp[vi][1] += fy;
        }

        // Scaled gravity + displacement cap + early convergence check
        let mut max_step = 0.0f32;
        for i in 0..n {
            disp[i][0] -= pos[i][0] * gravity;
            disp[i][1] -= pos[i][1] * gravity;
            let norm = (disp[i][0] * disp[i][0] + disp[i][1] * disp[i][1]).sqrt().max(1e-6);
            let step = norm.min(temp);
            max_step = max_step.max(step);
            pos[i][0] += (disp[i][0] / norm) * step;
            pos[i][1] += (disp[i][1] / norm) * step;
        }
        if max_step < 0.25 {
            break;
        }
        temp *= cool;
    }

    pos
}

/// True Sugiyama layered layout (directed edges only, cycle reversal, virtual dummy nodes, barycenter sweeps).
fn hierarchical_component(
    _nodes: &[u32],
    edges: &[(u32, u32, bool)],
    _comms: &[u32],
) -> Vec<[f32; 2]> {
    let n = _nodes.len();
    if n <= 1 {
        return vec![[0.0, 0.0]; n];
    }

    // Use directed edges exclusively (fall back to undirected if component has 0 directed edges).
    let has_directed = edges.iter().any(|e| e.2);
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indeg = vec![0usize; n];
    let mut outdeg = vec![0usize; n];
    for &(u, v, is_dir) in edges {
        if u == v || (has_directed && !is_dir) {
            continue;
        }
        let ui = u as usize;
        let vi = v as usize;
        adj[ui].push(vi);
        outdeg[ui] += 1;
        indeg[vi] += 1;
    }

    // Step 1: Greedy feedback-arc ordering (Eades-Lin-Smyth) to break cycles into a DAG.
    let mut alive = vec![true; n];
    let mut cur_in = indeg.clone();
    let mut cur_out = outdeg.clone();
    let mut rev_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (u, nbrs) in adj.iter().enumerate().take(n) {
        for &v in nbrs {
            rev_adj[v].push(u);
        }
    }
    let mut left_seq = Vec::with_capacity(n);
    let mut right_seq = Vec::with_capacity(n);
    let mut remaining = n;
    while remaining > 0 {
        // Remove all sinks
        while let Some(s) = (0..n).find(|&i| alive[i] && cur_out[i] == 0) {
            alive[s] = false;
            remaining -= 1;
            right_seq.push(s);
            for &p in &rev_adj[s] {
                if alive[p] {
                    cur_out[p] = cur_out[p].saturating_sub(1);
                }
            }
        }
        // Remove all sources
        while let Some(s) = (0..n).find(|&i| alive[i] && cur_in[i] == 0) {
            alive[s] = false;
            remaining -= 1;
            left_seq.push(s);
            for &c in &adj[s] {
                if alive[c] {
                    cur_in[c] = cur_in[c].saturating_sub(1);
                }
            }
        }
        if remaining == 0 {
            break;
        }
        // Pick node maximizing (outdeg - indeg)
        let best = (0..n)
            .filter(|&i| alive[i])
            .max_by_key(|&i| (cur_out[i] as isize - cur_in[i] as isize, std::cmp::Reverse(i)))
            .unwrap();
        alive[best] = false;
        remaining -= 1;
        left_seq.push(best);
        for &c in &adj[best] {
            if alive[c] {
                cur_in[c] = cur_in[c].saturating_sub(1);
            }
        }
        for &p in &rev_adj[best] {
            if alive[p] {
                cur_out[p] = cur_out[p].saturating_sub(1);
            }
        }
    }
    right_seq.reverse();
    left_seq.extend(right_seq);
    let mut topo_pos = vec![0usize; n];
    for (p, &u) in left_seq.iter().enumerate() {
        topo_pos[u] = p;
    }

    // Build acyclic forward DAG by reversing back-edges.
    let mut dag_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for u in 0..n {
        for &v in &adj[u] {
            if topo_pos[u] < topo_pos[v] {
                dag_adj[u].push(v);
            } else if topo_pos[u] > topo_pos[v] {
                dag_adj[v].push(u);
            }
        }
    }

    // Step 2: Longest-path layering.
    let mut layer = vec![0usize; n];
    for &u in &left_seq {
        let lu = layer[u];
        for &v in &dag_adj[u] {
            layer[v] = layer[v].max(lu + 1);
        }
    }
    let num_layers = layer.iter().copied().max().unwrap_or(0) + 1;

    // Step 3: Insert virtual dummy nodes for edges spanning > 1 layer (skip for very large components).
    let mut total_nodes = n;
    let mut layered_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut layered_rev: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut all_layers: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    for (u, &l) in layer.iter().enumerate() {
        all_layers[l].push(u);
    }
    let allow_dummies = n <= 600 && edges.len() <= 2000;
    for u in 0..n {
        for &v in &dag_adj[u] {
            let lu = layer[u];
            let lv = layer[v];
            if allow_dummies && lv > lu + 1 {
                let mut prev = u;
                for layer_row in all_layers.iter_mut().take(lv).skip(lu + 1) {
                    let dummy = total_nodes;
                    total_nodes += 1;
                    layered_adj.push(Vec::new());
                    layered_rev.push(Vec::new());
                    layer_row.push(dummy);
                    layered_adj[prev].push(dummy);
                    layered_rev[dummy].push(prev);
                    prev = dummy;
                }
                layered_adj[prev].push(v);
                layered_rev[v].push(prev);
            } else {
                layered_adj[u].push(v);
                layered_rev[v].push(u);
            }
        }
    }

    // Step 4: 6 alternating barycenter crossing-minimization sweeps.
    let mut order_in_layer = vec![0usize; total_nodes];
    let refresh_order = |all_layers: &[Vec<usize>], order: &mut [usize]| {
        for row in all_layers {
            for (pos, &u) in row.iter().enumerate() {
                order[u] = pos;
            }
        }
    };
    refresh_order(&all_layers, &mut order_in_layer);

    for _sweep in 0..3 {
        // Top-down pass
        for l in 1..num_layers {
            all_layers[l].sort_by(|&a, &b| {
                let ba = barycenter(&layered_rev[a], &order_in_layer);
                let bb = barycenter(&layered_rev[b], &order_in_layer);
                ba.total_cmp(&bb).then_with(|| a.cmp(&b))
            });
            refresh_order(&all_layers[l..=l], &mut order_in_layer);
        }
        // Bottom-up pass
        for l in (0..num_layers.saturating_sub(1)).rev() {
            all_layers[l].sort_by(|&a, &b| {
                let ba = barycenter(&layered_adj[a], &order_in_layer);
                let bb = barycenter(&layered_adj[b], &order_in_layer);
                ba.total_cmp(&bb).then_with(|| a.cmp(&b))
            });
            refresh_order(&all_layers[l..=l], &mut order_in_layer);
        }
    }

    // Step 5: Centered coordinate assignment (ignore dummy nodes in output).
    let x_gap = 165.0f32;
    let y_gap = 140.0f32;
    let mut pos = vec![[0.0f32, 0.0f32]; n];
    for (l, row) in all_layers.iter().enumerate() {
        let width = ((row.len().saturating_sub(1)) as f32) * x_gap;
        for (i, &u) in row.iter().enumerate() {
            if u < n {
                pos[u] = [(i as f32) * x_gap - width * 0.5, (l as f32) * y_gap];
            }
        }
    }
    pos
}

#[inline]
fn barycenter(neighbors: &[usize], order: &[usize]) -> f32 {
    if neighbors.is_empty() {
        return f32::MAX;
    }
    let sum: usize = neighbors.iter().map(|&u| order[u]).sum();
    (sum as f32) / (neighbors.len() as f32)
}

/// Centrality-ranked concentric radial layout ordered by community to minimize edge crossings.
fn radial_layout(part: &GraphPartition, analytics: &GraphAnalytics) -> Vec<[f32; 2]> {
    let n = part.nodes.len();
    let mut ordered: Vec<usize> = (0..n).collect();
    ordered.sort_by(|&a, &b| {
        analytics.pagerank[b]
            .total_cmp(&analytics.pagerank[a])
            .then_with(|| analytics.degree[b].cmp(&analytics.degree[a]))
            .then_with(|| a.cmp(&b))
    });

    let mut pos = vec![[0.0f32, 0.0f32]; n];
    pos[ordered[0]] = [0.0, 0.0];
    let mut idx = 1;
    let mut ring = 1usize;
    while idx < n {
        let cap = (ring * 8).max(8);
        let end = (idx + cap).min(n);
        let mut batch: Vec<usize> = ordered[idx..end].to_vec();
        // Sort ring members by community then node index for clean angular grouping.
        batch.sort_by_key(|&u| (analytics.community_ids[u], u));
        let radius = (ring as f32) * 140.0;
        let len = batch.len() as f32;
        for (j, u) in batch.into_iter().enumerate() {
            let angle = (2.0 * PI * (j as f32)) / len;
            pos[u] = [angle.cos() * radius, angle.sin() * radius];
        }
        idx = end;
        ring += 1;
    }
    fit_to_box(&mut pos, 1200.0, 820.0);
    pos
}

/// Community-clustered layout: force layout on Louvain communities, members packed in each cluster disk.
fn clustered_layout(part: &GraphPartition, analytics: &GraphAnalytics) -> Vec<[f32; 2]> {
    let n = part.nodes.len();
    let c_count = analytics.community_count.max(1);
    if c_count == 1 {
        return layout_with_component_packing(part, analytics, force_component);
    }

    let mut members: Vec<Vec<usize>> = vec![Vec::new(); c_count];
    for (u, &c) in analytics.community_ids.iter().enumerate() {
        members[c as usize].push(u);
    }

    // Build macro-graph between communities.
    let mut macro_seen: FxHashSet<(u32, u32)> = FxHashSet::default();
    let mut macro_edges: Vec<(u32, u32, bool)> = Vec::new();
    for ei in 0..part.edges.len() {
        let u = part.edges.src[ei];
        let v = part.edges.dst[ei];
        if u == INVALID_NODE_IDX || v == INVALID_NODE_IDX {
            continue;
        }
        let cu = analytics.community_ids[u as usize];
        let cv = analytics.community_ids[v as usize];
        if cu == cv {
            continue;
        }
        let key = if cu < cv { (cu, cv) } else { (cv, cu) };
        if macro_seen.insert(key) {
            macro_edges.push((key.0, key.1, false));
        }
    }
    let dummy_nodes: Vec<u32> = (0..c_count as u32).collect();
    let dummy_comms: Vec<u32> = (0..c_count as u32).collect();
    let mut centers = force_component(&dummy_nodes, &macro_edges, &dummy_comms);
    let macro_span = (c_count as f32).sqrt() * 280.0;
    normalize_span(&mut centers, macro_span.max(360.0));

    let mut pos = vec![[0.0f32, 0.0f32]; n];
    for (cid, group) in members.into_iter().enumerate() {
        let [cx, cy] = centers[cid];
        if group.len() == 1 {
            pos[group[0]] = [cx, cy];
            continue;
        }
        // Pack community members along a sunflower spiral (zero overlap, radius ~ sqrt(k)).
        let step = 36.0f32;
        for (k, u) in group.into_iter().enumerate() {
            let r = step * ((k as f32) + 0.5).sqrt();
            let a = (k as f32) * GOLDEN_ANGLE;
            pos[u] = [cx + a.cos() * r, cy + a.sin() * r];
        }
    }
    fit_to_box(&mut pos, 1280.0, 880.0);
    pos
}

/// Multi-partition Workspace Catalog layout (`graph_ids` + cross-graph link pairs).
pub fn compute_catalog_layout(
    graph_ids: &[String],
    xref_edges: &[(String, String)],
) -> FxHashMap<String, [f32; 2]> {
    let mut sorted = graph_ids.to_vec();
    sorted.sort();
    let n = sorted.len();
    let mut out = FxHashMap::default();
    if n == 0 {
        return out;
    }
    if n == 1 {
        out.insert(sorted[0].clone(), [0.0, 0.0]);
        return out;
    }
    let idx: FxHashMap<&str, u32> = sorted
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i as u32))
        .collect();
    let edges: Vec<(u32, u32, bool)> = xref_edges
        .iter()
        .filter_map(|(a, b)| {
            let &ua = idx.get(a.as_str())?;
            let &vb = idx.get(b.as_str())?;
            (ua != vb).then_some((ua, vb, false))
        })
        .collect();
    let nodes: Vec<u32> = (0..n as u32).collect();
    let comms = vec![0u32; n];
    let mut pos = force_component(&nodes, &edges, &comms);
    fit_to_box(&mut pos, 900.0, 600.0);
    for (i, gid) in sorted.into_iter().enumerate() {
        out.insert(gid, pos[i]);
    }
    out
}

/// Multi-partition Combined Universe cluster centers respecting each partition's actual size.
pub fn compute_combined_offsets(
    partition_sizes: &[(String, usize)],
    xref_edges: &[(String, String)],
) -> FxHashMap<String, [f32; 2]> {
    let mut items = partition_sizes.to_vec();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let n = items.len();
    let mut out = FxHashMap::default();
    if n == 0 {
        return out;
    }
    if n == 1 {
        out.insert(items[0].0.clone(), [0.0, 0.0]);
        return out;
    }
    let idx: FxHashMap<&str, u32> = items
        .iter()
        .enumerate()
        .map(|(i, (s, _))| (s.as_str(), i as u32))
        .collect();
    let edges: Vec<(u32, u32, bool)> = xref_edges
        .iter()
        .filter_map(|(a, b)| {
            let &ua = idx.get(a.as_str())?;
            let &vb = idx.get(b.as_str())?;
            (ua != vb).then_some((ua, vb, false))
        })
        .collect();
    let nodes: Vec<u32> = (0..n as u32).collect();
    let comms = vec![0u32; n];
    let mut pos = force_component(&nodes, &edges, &comms);
    let max_size = items.iter().map(|(_, s)| *s).max().unwrap_or(1) as f32;
    let spacing = (max_size.sqrt() * 140.0).clamp(900.0, 2400.0);
    let span = ((n as f32).sqrt() * spacing).max(1200.0);
    normalize_span(&mut pos, span);
    for (i, (gid, _)) in items.into_iter().enumerate() {
        out.insert(gid, pos[i]);
    }
    out
}
