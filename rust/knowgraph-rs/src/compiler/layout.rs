//! Deterministic pure-Rust server-side AOT coordinate computation (force, hierarchical, concentric).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

fn normalize_coords(
    coords: &HashMap<String, (f64, f64)>,
    width: f64,
    height: f64,
) -> HashMap<String, Point> {
    if coords.is_empty() {
        return HashMap::new();
    }
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &(x, y) in coords.values() {
        if x < min_x {
            min_x = x;
        }
        if x > max_x {
            max_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if y > max_y {
            max_y = y;
        }
    }
    let span_x = (max_x - min_x).max(1e-6);
    let span_y = (max_y - min_y).max(1e-6);
    let cx = (min_x + max_x) / 2.0;
    let cy = (min_y + max_y) / 2.0;
    let scale = if coords.len() == 1 {
        1.0
    } else {
        (width / span_x).min(height / span_y)
    };

    let mut out = HashMap::with_capacity(coords.len());
    for (nid, &(x, y)) in coords {
        let mut nx = (x - cx) * scale;
        let mut ny = (y - cy) * scale;
        if !(nx.is_finite() && ny.is_finite()) {
            nx = 0.0;
            ny = 0.0;
        }
        out.insert(
            nid.clone(),
            Point {
                x: (nx * 100.0).round() / 100.0,
                y: (ny * 100.0).round() / 100.0,
            },
        );
    }
    out
}

const BARNES_HUT_THRESHOLD: usize = 250;
const BARNES_HUT_THETA: f64 = 0.7;
const BARNES_HUT_MAX_DEPTH: usize = 40;

#[derive(Debug, Clone)]
struct QuadNode {
    cx: f64,
    cy: f64,
    half_size: f64,
    mass: f64,
    com_x: f64,
    com_y: f64,
    /// Single body index if this leaf holds exactly one body.
    body: Option<usize>,
    /// Children indices: [NW, NE, SW, SE].
    children: Option<[usize; 4]>,
}

impl QuadNode {
    fn new(cx: f64, cy: f64, half_size: f64) -> Self {
        Self {
            cx,
            cy,
            half_size,
            mass: 0.0,
            com_x: 0.0,
            com_y: 0.0,
            body: None,
            children: None,
        }
    }

    fn quadrant(&self, x: f64, y: f64) -> usize {
        let east = usize::from(x >= self.cx);
        let south = usize::from(y >= self.cy);
        south * 2 + east
    }
}

struct QuadTree {
    nodes: Vec<QuadNode>,
}

impl QuadTree {
    fn build(pos: &[(f64, f64)]) -> Self {
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for &(x, y) in pos {
            if x < min_x {
                min_x = x;
            }
            if x > max_x {
                max_x = x;
            }
            if y < min_y {
                min_y = y;
            }
            if y > max_y {
                max_y = y;
            }
        }
        let span = (max_x - min_x).max(max_y - min_y).max(1.0);
        let half_size = span * 0.5 + 1.0;
        let cx = (min_x + max_x) * 0.5;
        let cy = (min_y + max_y) * 0.5;

        let mut tree = Self {
            nodes: Vec::with_capacity(pos.len() * 2),
        };
        tree.nodes.push(QuadNode::new(cx, cy, half_size));
        for (idx, &(x, y)) in pos.iter().enumerate() {
            tree.insert(0, idx, x, y, pos, 0);
        }
        tree
    }

    fn ensure_children(&mut self, node_idx: usize) -> [usize; 4] {
        if let Some(c) = self.nodes[node_idx].children {
            return c;
        }
        let cx = self.nodes[node_idx].cx;
        let cy = self.nodes[node_idx].cy;
        let q = self.nodes[node_idx].half_size * 0.5;
        let base = self.nodes.len();
        self.nodes.push(QuadNode::new(cx - q, cy - q, q)); // NW
        self.nodes.push(QuadNode::new(cx + q, cy - q, q)); // NE
        self.nodes.push(QuadNode::new(cx - q, cy + q, q)); // SW
        self.nodes.push(QuadNode::new(cx + q, cy + q, q)); // SE
        let children = [base, base + 1, base + 2, base + 3];
        self.nodes[node_idx].children = Some(children);
        children
    }

    fn insert(
        &mut self,
        node_idx: usize,
        body_idx: usize,
        x: f64,
        y: f64,
        pos: &[(f64, f64)],
        depth: usize,
    ) {
        let new_mass = self.nodes[node_idx].mass + 1.0;
        self.nodes[node_idx].com_x =
            (self.nodes[node_idx].com_x * self.nodes[node_idx].mass + x) / new_mass;
        self.nodes[node_idx].com_y =
            (self.nodes[node_idx].com_y * self.nodes[node_idx].mass + y) / new_mass;
        self.nodes[node_idx].mass = new_mass;

        if self.nodes[node_idx].children.is_some() {
            let quad = self.nodes[node_idx].quadrant(x, y);
            let child = self.nodes[node_idx].children.unwrap()[quad];
            self.insert(child, body_idx, x, y, pos, depth + 1);
            return;
        }

        if let Some(existing_idx) = self.nodes[node_idx].body.take() {
            if depth >= BARNES_HUT_MAX_DEPTH {
                // Coincident points at max depth: keep aggregated mass/CoM without subdividing.
                return;
            }
            let children = self.ensure_children(node_idx);
            let (ex, ey) = pos[existing_idx];
            let eq = self.nodes[node_idx].quadrant(ex, ey);
            self.insert(children[eq], existing_idx, ex, ey, pos, depth + 1);
            let nq = self.nodes[node_idx].quadrant(x, y);
            self.insert(children[nq], body_idx, x, y, pos, depth + 1);
        } else if (self.nodes[node_idx].mass - 1.0).abs() < f64::EPSILON {
            self.nodes[node_idx].body = Some(body_idx);
        }
    }

    fn compute_repulsion(&self, target_idx: usize, x: f64, y: f64, k2: f64) -> (f64, f64) {
        let theta_sq = BARNES_HUT_THETA * BARNES_HUT_THETA;
        let mut fx = 0.0_f64;
        let mut fy = 0.0_f64;
        let mut stack = Vec::with_capacity(64);
        stack.push(0usize);

        while let Some(node_idx) = stack.pop() {
            let node = &self.nodes[node_idx];
            if node.mass == 0.0 {
                continue;
            }
            if node.body == Some(target_idx) && node.children.is_none() {
                continue;
            }
            let dx = x - node.com_x;
            let dy = y - node.com_y;
            let raw_dist_sq = dx * dx + dy * dy;
            let size = node.half_size * 2.0;

            if node.children.is_none() || (size * size < theta_sq * raw_dist_sq) {
                if raw_dist_sq < 1e-12 && node.mass <= 1.0 {
                    continue;
                }
                let dist_sq = raw_dist_sq.max(1e-4);
                let factor = (k2 * node.mass) / dist_sq;
                fx += dx * factor;
                fy += dy * factor;
            } else if let Some(children) = node.children {
                for &child in &children {
                    if self.nodes[child].mass > 0.0 {
                        stack.push(child);
                    }
                }
            }
        }
        (fx, fy)
    }
}

/// Deterministic Fruchterman-Reingold force-directed layout in pure Rust.
fn force_layout(node_ids: &[String], edges: &[(String, String)]) -> HashMap<String, (f64, f64)> {
    let n = node_ids.len();
    if n == 0 {
        return HashMap::new();
    }
    if n == 1 {
        let mut m = HashMap::new();
        m.insert(node_ids[0].clone(), (0.0, 0.0));
        return m;
    }

    let idx_map: HashMap<&str, usize> = node_ids
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();

    let radius = (45.0 * (n as f64).sqrt()).max(120.0);
    let mut pos: Vec<(f64, f64)> = (0..n)
        .map(|i| {
            let angle = (2.0 * PI * (i as f64)) / (n as f64);
            (angle.cos() * radius, angle.sin() * radius)
        })
        .collect();

    let edge_pairs: Vec<(usize, usize)> = edges
        .iter()
        .filter_map(|(u, v)| {
            let &ui = idx_map.get(u.as_str())?;
            let &vi = idx_map.get(v.as_str())?;
            if ui != vi {
                Some((ui, vi))
            } else {
                None
            }
        })
        .collect();

    let area = (400.0_f64 * 400.0_f64).max((n as f64) * 18_000.0);
    let k = (area / (n as f64)).sqrt();
    let k2 = k * k;
    let iterations = if n <= 400 { 75 } else { 40 };
    let mut temp = area.sqrt() * 0.12;
    let use_barnes_hut = n > BARNES_HUT_THRESHOLD;

    let mut disp = vec![(0.0_f64, 0.0_f64); n];
    for _ in 0..iterations {
        disp.fill((0.0, 0.0));

        if use_barnes_hut {
            let tree = QuadTree::build(&pos);
            for i in 0..n {
                let (xi, yi) = pos[i];
                let (fx, fy) = tree.compute_repulsion(i, xi, yi, k2);
                disp[i].0 += fx;
                disp[i].1 += fy;
            }
        } else {
            // Pairwise repulsion without sqrt(): fx = dx * (k2 / dist_sq)
            for i in 0..n {
                let (xi, yi) = pos[i];
                for j in (i + 1)..n {
                    let dx = xi - pos[j].0;
                    let dy = yi - pos[j].1;
                    let dist_sq = (dx * dx + dy * dy).max(1e-4);
                    let factor = k2 / dist_sq;
                    let fx = dx * factor;
                    let fy = dy * factor;
                    disp[i].0 += fx;
                    disp[i].1 += fy;
                    disp[j].0 -= fx;
                    disp[j].1 -= fy;
                }
            }
        }

        // Edge attraction
        for &(u, v) in &edge_pairs {
            let dx = pos[u].0 - pos[v].0;
            let dy = pos[u].1 - pos[v].1;
            let dist = (dx * dx + dy * dy).sqrt().max(1e-2);
            let att = (dist * dist) / k;
            let fx = (dx / dist) * att;
            let fy = (dy / dist) * att;
            disp[u].0 -= fx;
            disp[u].1 -= fy;
            disp[v].0 += fx;
            disp[v].1 += fy;
        }

        // Mild center gravity + temperature step
        for i in 0..n {
            disp[i].0 -= pos[i].0 * 0.015;
            disp[i].1 -= pos[i].1 * 0.015;
            let norm = (disp[i].0 * disp[i].0 + disp[i].1 * disp[i].1)
                .sqrt()
                .max(1e-6);
            let step = norm.min(temp);
            pos[i].0 += (disp[i].0 / norm) * step;
            pos[i].1 += (disp[i].1 / norm) * step;
        }
        temp *= 0.94;
    }

    node_ids
        .iter()
        .enumerate()
        .map(|(i, nid)| (nid.clone(), pos[i]))
        .collect()
}

/// Layered Sugiyama-style topological hierarchy (handles cycles deterministically).
fn hierarchical_layout(
    node_ids: &[String],
    directed_edges: &[(String, String)],
) -> HashMap<String, (f64, f64)> {
    if node_ids.is_empty() {
        return HashMap::new();
    }
    let node_set: BTreeSet<&str> = node_ids.iter().map(|s| s.as_str()).collect();
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut indeg: HashMap<&str, usize> = node_ids.iter().map(|s| (s.as_str(), 0)).collect();

    for (u, v) in directed_edges {
        if node_set.contains(u.as_str()) && node_set.contains(v.as_str()) && u != v {
            adj.entry(u.as_str()).or_default().push(v.as_str());
            *indeg.entry(v.as_str()).or_insert(0) += 1;
        }
    }
    for list in adj.values_mut() {
        list.sort_unstable();
    }

    let mut layer: HashMap<&str, usize> = HashMap::new();
    let mut remaining: BTreeSet<&str> = node_ids.iter().map(|s| s.as_str()).collect();
    let mut queue: VecDeque<&str> = node_ids
        .iter()
        .map(|s| s.as_str())
        .filter(|nid| indeg.get(nid).copied().unwrap_or(0) == 0)
        .collect();

    while !remaining.is_empty() {
        if queue.is_empty() {
            if let Some(&best) = remaining
                .iter()
                .min_by_key(|&&x| (indeg.get(x).copied().unwrap_or(0), x))
            {
                queue.push_back(best);
            }
        }
        while let Some(u) = queue.pop_front() {
            if !remaining.remove(u) {
                continue;
            }
            let u_layer = layer.get(u).copied().unwrap_or(0);
            layer.insert(u, u_layer);
            if let Some(neighbors) = adj.get(u) {
                for &v in neighbors {
                    if remaining.contains(v) {
                        let cur = layer.get(v).copied().unwrap_or(0);
                        layer.insert(v, cur.max(u_layer + 1));
                        let entry = indeg.entry(v).or_insert(0);
                        *entry = entry.saturating_sub(1);
                        if *entry == 0 {
                            queue.push_back(v);
                        }
                    }
                }
            }
        }
    }

    let mut by_layer: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for nid in node_ids {
        let lvl = layer.get(nid.as_str()).copied().unwrap_or(0);
        by_layer.entry(lvl).or_default().push(nid.as_str());
    }

    let mut coords = HashMap::with_capacity(node_ids.len());
    let y_gap = 150.0;
    let x_gap = 185.0;
    for (lvl, mut row) in by_layer {
        row.sort_unstable();
        let total_w = (row.len().saturating_sub(1) as f64) * x_gap;
        for (i, nid) in row.into_iter().enumerate() {
            coords.insert(
                nid.to_string(),
                ((i as f64) * x_gap - total_w / 2.0, (lvl as f64) * y_gap),
            );
        }
    }
    coords
}

/// Place highest-degree hub nodes near center, lower-degree nodes on outer rings.
fn concentric_layout(
    node_ids: &[String],
    degrees: &HashMap<String, usize>,
) -> HashMap<String, (f64, f64)> {
    if node_ids.is_empty() {
        return HashMap::new();
    }
    let mut ordered: Vec<&String> = node_ids.iter().collect();
    ordered.sort_by(|a, b| {
        let da = degrees.get(*a).copied().unwrap_or(0);
        let db = degrees.get(*b).copied().unwrap_or(0);
        db.cmp(&da).then_with(|| a.cmp(b))
    });

    let mut coords = HashMap::with_capacity(node_ids.len());
    coords.insert(ordered[0].clone(), (0.0, 0.0));
    let mut idx = 1;
    let mut ring = 1usize;
    while idx < ordered.len() {
        let cap = (ring * 8).max(6);
        let end = (idx + cap).min(ordered.len());
        let batch = &ordered[idx..end];
        let radius = (ring as f64) * 155.0;
        for (j, nid) in batch.iter().enumerate() {
            let angle = (2.0 * PI * (j as f64)) / (batch.len() as f64);
            coords.insert((*nid).clone(), (angle.cos() * radius, angle.sin() * radius));
        }
        idx = end;
        ring += 1;
    }
    coords
}

pub fn compute_single_layout(
    layout_name: &str,
    node_ids: &[String],
    edges: &[(String, String)],
) -> HashMap<String, Point> {
    let mut sorted_ids = node_ids.to_vec();
    sorted_ids.sort();

    let raw = match layout_name {
        "hierarchical" => hierarchical_layout(&sorted_ids, edges),
        "concentric" => {
            let mut degrees: HashMap<String, usize> =
                sorted_ids.iter().map(|nid| (nid.clone(), 0)).collect();
            for (u, v) in edges {
                if let Some(d) = degrees.get_mut(u) {
                    *d += 1;
                }
                if let Some(d) = degrees.get_mut(v) {
                    *d += 1;
                }
            }
            concentric_layout(&sorted_ids, &degrees)
        }
        _ => force_layout(&sorted_ids, edges),
    };
    normalize_coords(&raw, 1200.0, 820.0)
}

pub fn compute_graph_layouts_filtered(
    node_ids: &[String],
    edges: &[(String, String)],
    layouts: Option<&[&str]>,
) -> HashMap<&'static str, HashMap<String, Point>> {
    let mut sorted_ids = node_ids.to_vec();
    sorted_ids.sort();

    let want = |name: &str| -> bool {
        match layouts {
            None => true,
            Some(list) => list.contains(&name),
        }
    };

    let mut out = HashMap::new();
    if want("force") {
        let raw_force = force_layout(&sorted_ids, edges);
        out.insert("force", normalize_coords(&raw_force, 1200.0, 820.0));
    }
    if want("hierarchical") {
        let raw_hier = hierarchical_layout(&sorted_ids, edges);
        out.insert("hierarchical", normalize_coords(&raw_hier, 1200.0, 820.0));
    }
    if want("concentric") {
        let mut degrees: HashMap<String, usize> =
            sorted_ids.iter().map(|nid| (nid.clone(), 0)).collect();
        for (u, v) in edges {
            if let Some(d) = degrees.get_mut(u) {
                *d += 1;
            }
            if let Some(d) = degrees.get_mut(v) {
                *d += 1;
            }
        }
        let raw_conc = concentric_layout(&sorted_ids, &degrees);
        out.insert("concentric", normalize_coords(&raw_conc, 1200.0, 820.0));
    }
    out
}

pub fn compute_graph_layouts(
    node_ids: &[String],
    edges: &[(String, String)],
) -> HashMap<&'static str, HashMap<String, Point>> {
    compute_graph_layouts_filtered(node_ids, edges, None)
}

/// Pin surviving nodes to precomputed coordinates and place only unpinned (delta-added) nodes
/// relative to the centroid of their neighbors (task 7.3.4).
pub fn compute_force_layout_pinned(
    node_ids: &[String],
    edges: &[(String, String)],
    pinned_coords: &HashMap<String, [f64; 2]>,
) -> HashMap<String, Point> {
    if node_ids.is_empty() {
        return HashMap::new();
    }
    let mut sorted_ids = node_ids.to_vec();
    sorted_ids.sort();

    let mut out: HashMap<String, Point> = HashMap::with_capacity(sorted_ids.len());
    let mut unpinned: Vec<&String> = Vec::new();
    for nid in &sorted_ids {
        if let Some(&[x, y]) = pinned_coords.get(nid) {
            out.insert(nid.clone(), Point { x, y });
        } else {
            unpinned.push(nid);
        }
    }

    if unpinned.is_empty() {
        return out;
    }

    // Build adjacency map for unpinned nodes only.
    let unpinned_set: HashSet<&str> = unpinned.iter().map(|s| s.as_str()).collect();
    let mut neighbors: HashMap<&str, Vec<&str>> = HashMap::new();
    for (u, v) in edges {
        if unpinned_set.contains(u.as_str()) {
            neighbors.entry(u.as_str()).or_default().push(v.as_str());
        }
        if unpinned_set.contains(v.as_str()) {
            neighbors.entry(v.as_str()).or_default().push(u.as_str());
        }
    }

    // Fallback ring radius for isolated unpinned nodes.
    let (mut max_r, mut count_p) = (120.0_f64, 0usize);
    for pt in out.values() {
        let r = (pt.x * pt.x + pt.y * pt.y).sqrt();
        if r > max_r {
            max_r = r;
        }
        count_p += 1;
    }
    let fallback_radius = if count_p == 0 {
        (45.0 * (unpinned.len() as f64).sqrt()).max(120.0)
    } else {
        max_r + 120.0
    };

    for (idx, nid) in unpinned.iter().enumerate() {
        let mut sx = 0.0_f64;
        let mut sy = 0.0_f64;
        let mut cnt = 0usize;
        if let Some(nbrs) = neighbors.get(nid.as_str()) {
            for &nbr in nbrs {
                if let Some(pt) = out.get(nbr) {
                    sx += pt.x;
                    sy += pt.y;
                    cnt += 1;
                }
            }
        }
        let angle = (2.0 * PI * (idx as f64)) / (unpinned.len().max(1) as f64);
        let (x, y) = if cnt > 0 {
            let cx = sx / (cnt as f64);
            let cy = sy / (cnt as f64);
            // Small deterministic offset around neighbor centroid so multiple added nodes don't overlap.
            (cx + angle.cos() * 48.0, cy + angle.sin() * 48.0)
        } else {
            (angle.cos() * fallback_radius, angle.sin() * fallback_radius)
        };
        out.insert(
            (*nid).clone(),
            Point {
                x: (x * 100.0).round() / 100.0,
                y: (y * 100.0).round() / 100.0,
            },
        );
    }
    out
}

pub fn compute_meta_graph_layout(
    slugs: &[String],
    xref_edges: &[(String, String)],
) -> HashMap<String, Point> {
    let mut sorted_slugs = slugs.to_vec();
    sorted_slugs.sort();
    if sorted_slugs.is_empty() {
        return HashMap::new();
    }
    if sorted_slugs.len() == 1 {
        let mut m = HashMap::new();
        m.insert(sorted_slugs[0].clone(), Point { x: 0.0, y: 0.0 });
        return m;
    }
    let raw = force_layout(&sorted_slugs, xref_edges);
    normalize_coords(&raw, 900.0, 600.0)
}

pub fn compute_overview_cluster_offsets(slugs: &[String]) -> HashMap<String, (f64, f64)> {
    let mut sorted_slugs = slugs.to_vec();
    sorted_slugs.sort();
    let n = sorted_slugs.len();
    if n == 0 {
        return HashMap::new();
    }
    if n == 1 {
        let mut m = HashMap::new();
        m.insert(sorted_slugs[0].clone(), (0.0, 0.0));
        return m;
    }
    let cols = ((n as f64).sqrt().ceil() as usize).max(1);
    let spacing_x = 1550.0;
    let spacing_y = 1150.0;
    let mut offsets = HashMap::with_capacity(n);
    for (i, slug) in sorted_slugs.into_iter().enumerate() {
        let r = i / cols;
        let c = i % cols;
        offsets.insert(slug, ((c as f64) * spacing_x, (r as f64) * spacing_y));
    }
    offsets
}
