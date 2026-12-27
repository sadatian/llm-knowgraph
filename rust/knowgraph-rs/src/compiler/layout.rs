//! Deterministic pure-Rust server-side AOT coordinate computation (force, hierarchical, concentric).

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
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

    let mut disp = vec![(0.0_f64, 0.0_f64); n];
    for _ in 0..iterations {
        disp.fill((0.0, 0.0));

        // Pairwise repulsion (symmetric O(n^2 / 2))
        for i in 0..n {
            let (xi, yi) = pos[i];
            for j in (i + 1)..n {
                let dx = xi - pos[j].0;
                let dy = yi - pos[j].1;
                let dist = (dx * dx + dy * dy).sqrt().max(1e-2);
                let rep = k2 / dist;
                let fx = (dx / dist) * rep;
                let fy = (dy / dist) * rep;
                disp[i].0 += fx;
                disp[i].1 += fy;
                disp[j].0 -= fx;
                disp[j].1 -= fy;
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

pub fn compute_graph_layouts(
    node_ids: &[String],
    edges: &[(String, String)],
) -> HashMap<&'static str, HashMap<String, Point>> {
    let mut sorted_ids = node_ids.to_vec();
    sorted_ids.sort();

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

    let raw_force = force_layout(&sorted_ids, edges);
    let raw_hier = hierarchical_layout(&sorted_ids, edges);
    let raw_conc = concentric_layout(&sorted_ids, &degrees);

    let mut out = HashMap::with_capacity(3);
    out.insert("force", normalize_coords(&raw_force, 1200.0, 820.0));
    out.insert("hierarchical", normalize_coords(&raw_hier, 1200.0, 820.0));
    out.insert("concentric", normalize_coords(&raw_conc, 1200.0, 820.0));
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
