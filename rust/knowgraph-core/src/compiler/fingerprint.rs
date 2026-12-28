//! Hierarchical metadata fingerprinting & dirty-slug diffing (RULE_TRUTH compliant).

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

use crate::models::{delta_filename_re, FileStat};
use crate::COMPILER_VERSION;

fn hash_lines(lines: &[String]) -> String {
    let mut hasher = Sha256::new();
    for line in lines {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

#[derive(Debug, Clone)]
pub struct RepoInventory {
    pub all_files: Vec<FileStat>,
    pub schema_file: Option<FileStat>,
    pub index_file: Option<FileStat>,
    pub graph_files: BTreeMap<String, FileStat>,
    pub delta_files: BTreeMap<String, Vec<FileStat>>,
    pub orphan_deltas: Vec<FileStat>,
    pub malformed_deltas: Vec<FileStat>,
    pub archive_files: Vec<FileStat>,
    pub other_root_files: Vec<FileStat>,
}

#[derive(Debug, Clone)]
pub struct RepoFingerprint {
    pub compiler_version: String,
    pub schema_hash: String,
    pub index_hash: String,
    pub archive_hash: String,
    pub repo_meta_hash: String,
    pub slug_hashes: BTreeMap<String, String>,
    pub global_hash: String,
}

#[derive(Debug, Clone)]
pub struct CacheDiff {
    pub full_rebuild: bool,
    pub dirty_slugs: HashSet<String>,
    pub deleted_slugs: HashSet<String>,
    pub index_dirty: bool,
    pub archive_dirty: bool,
    pub repo_meta_dirty: bool,
}

impl CacheDiff {
    pub fn is_clean_hit(&self) -> bool {
        !self.full_rebuild
            && self.dirty_slugs.is_empty()
            && self.deleted_slugs.is_empty()
            && !self.index_dirty
            && !self.archive_dirty
            && !self.repo_meta_dirty
    }
}

pub fn scan_inventory(mut files: Vec<FileStat>) -> RepoInventory {
    files.sort_by(|a, b| a.relpath.cmp(&b.relpath));
    let mut inv = RepoInventory {
        all_files: files.clone(),
        schema_file: None,
        index_file: None,
        graph_files: BTreeMap::new(),
        delta_files: BTreeMap::new(),
        orphan_deltas: Vec::new(),
        malformed_deltas: Vec::new(),
        archive_files: Vec::new(),
        other_root_files: Vec::new(),
    };

    let mut raw_deltas = Vec::new();
    for st in files {
        let rel = st.relpath.as_str();
        if rel == "schema.json" {
            inv.schema_file = Some(st);
        } else if rel == "index.json" {
            inv.index_file = Some(st);
        } else if let Some(rest) = rel.strip_prefix("graphs/").and_then(|r| r.strip_suffix(".jsonl")) {
            inv.graph_files.insert(rest.to_string(), st);
        } else if rel.starts_with("deltas/") && rel.ends_with(".jsonl") {
            raw_deltas.push(st);
        } else if rel.starts_with("archive/") {
            inv.archive_files.push(st);
        } else if !rel.contains('/') {
            inv.other_root_files.push(st);
        }
    }

    let d_re = delta_filename_re();
    let known_slugs: HashSet<String> = inv.graph_files.keys().cloned().collect();
    for st in raw_deltas {
        let fname = st.relpath.strip_prefix("deltas/").unwrap_or(&st.relpath);
        if let Some(caps) = d_re.captures(fname) {
            let slug = caps.name("slug").unwrap().as_str().to_string();
            inv.delta_files.entry(slug).or_default().push(st);
        } else {
            inv.malformed_deltas.push(st.clone());
            // P2-6: Prefer longest known graph slug prefix before splitting on first "__".
            let matched_slug = known_slugs
                .iter()
                .filter(|s| fname.starts_with(&format!("{s}__")))
                .max_by_key(|s| s.len())
                .cloned();
            if let Some(slug) = matched_slug {
                inv.delta_files.entry(slug).or_default().push(st);
            } else if let Some((slug, _)) = fname.split_once("__") {
                inv.delta_files
                    .entry(slug.to_string())
                    .or_default()
                    .push(st);
            } else {
                inv.orphan_deltas.push(st);
            }
        }
    }

    for list in inv.delta_files.values_mut() {
        list.sort_by(|a, b| a.relpath.cmp(&b.relpath));
    }
    inv.archive_files.sort_by(|a, b| a.relpath.cmp(&b.relpath));
    inv
}

pub fn compute_fingerprint(inv: &RepoInventory) -> RepoFingerprint {
    let schema_hash = match &inv.schema_file {
        Some(f) => hash_lines(&[f.fingerprint_key()]),
        None => hash_lines(&["missing_schema".to_string()]),
    };
    let index_hash = match &inv.index_file {
        Some(f) => hash_lines(&[f.fingerprint_key()]),
        None => hash_lines(&["missing_index".to_string()]),
    };
    let archive_lines: Vec<String> = inv.archive_files.iter().map(|f| f.fingerprint_key()).collect();
    let archive_hash = hash_lines(&archive_lines);

    let repo_meta_lines: Vec<String> = inv.all_files.iter().map(|f| f.fingerprint_key()).collect();
    let repo_meta_hash = hash_lines(&repo_meta_lines);

    let mut all_slugs: HashSet<String> = inv.graph_files.keys().cloned().collect();
    all_slugs.extend(inv.delta_files.keys().cloned());
    let mut sorted_slugs: Vec<String> = all_slugs.into_iter().collect();
    sorted_slugs.sort();

    let mut slug_hashes = BTreeMap::new();
    for slug in sorted_slugs {
        let mut parts = vec![format!("schema|{schema_hash}")];
        if let Some(gf) = inv.graph_files.get(&slug) {
            parts.push(format!("graph|{}", gf.fingerprint_key()));
        }
        if let Some(deltas) = inv.delta_files.get(&slug) {
            for d in deltas {
                parts.push(format!("delta|{}", d.fingerprint_key()));
            }
        }
        slug_hashes.insert(slug, hash_lines(&parts));
    }

    let mut global_parts = vec![
        format!("compiler|{COMPILER_VERSION}"),
        format!("schema|{schema_hash}"),
        format!("index|{index_hash}"),
        format!("archive|{archive_hash}"),
        format!("repo_meta|{repo_meta_hash}"),
    ];
    for (s, h) in &slug_hashes {
        global_parts.push(format!("slug|{s}|{h}"));
    }
    let global_hash = hash_lines(&global_parts);

    RepoFingerprint {
        compiler_version: COMPILER_VERSION.to_string(),
        schema_hash,
        index_hash,
        archive_hash,
        repo_meta_hash,
        slug_hashes,
        global_hash,
    }
}

pub fn diff_manifest(current: &RepoFingerprint, prev: Option<&RepoFingerprint>) -> CacheDiff {
    let Some(cached) = prev else {
        return CacheDiff {
            full_rebuild: true,
            dirty_slugs: current.slug_hashes.keys().cloned().collect(),
            deleted_slugs: HashSet::new(),
            index_dirty: true,
            archive_dirty: true,
            repo_meta_dirty: true,
        };
    };

    if cached.compiler_version != current.compiler_version
        || cached.schema_hash != current.schema_hash
    {
        return CacheDiff {
            full_rebuild: true,
            dirty_slugs: current.slug_hashes.keys().cloned().collect(),
            deleted_slugs: HashSet::new(),
            index_dirty: true,
            archive_dirty: true,
            repo_meta_dirty: true,
        };
    }

    let dirty_slugs: HashSet<String> = current
        .slug_hashes
        .iter()
        .filter(|(slug, h)| cached.slug_hashes.get(*slug) != Some(*h))
        .map(|(slug, _)| slug.clone())
        .collect();

    let deleted_slugs: HashSet<String> = cached
        .slug_hashes
        .keys()
        .filter(|slug| !current.slug_hashes.contains_key(*slug))
        .cloned()
        .collect();

    CacheDiff {
        full_rebuild: false,
        dirty_slugs,
        deleted_slugs,
        index_dirty: cached.index_hash != current.index_hash,
        archive_dirty: cached.archive_hash != current.archive_hash,
        repo_meta_dirty: cached.repo_meta_hash != current.repo_meta_hash,
    }
}
