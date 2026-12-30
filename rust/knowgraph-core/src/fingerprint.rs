//! Hierarchical metadata fingerprinting and incremental dirty-partition diffing.

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

use crate::schema::{parse_delta_filename, FileStat};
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
    /// Legacy v1.1/v1.2 delta logs auto-merged read-only at load time if present.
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
    pub partition_hashes: BTreeMap<String, String>,
    pub global_hash: String,
}

#[derive(Debug, Clone)]
pub struct CacheDiff {
    pub full_rebuild: bool,
    pub dirty_partitions: HashSet<String>,
    pub deleted_partitions: HashSet<String>,
    pub index_dirty: bool,
    pub archive_dirty: bool,
    pub repo_meta_dirty: bool,
}

impl CacheDiff {
    pub fn is_clean_hit(&self) -> bool {
        !self.full_rebuild
            && self.dirty_partitions.is_empty()
            && self.deleted_partitions.is_empty()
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
        } else if let Some(rest) = rel
            .strip_prefix("graphs/")
            .and_then(|r| r.strip_suffix(".jsonl"))
        {
            inv.graph_files.insert(rest.to_string(), st);
        } else if rel.starts_with("deltas/") && rel.ends_with(".jsonl") {
            raw_deltas.push(st);
        } else if rel.starts_with("archive/") {
            inv.archive_files.push(st);
        } else if !rel.contains('/') {
            inv.other_root_files.push(st);
        }
    }

    let known_ids: HashSet<String> = inv.graph_files.keys().cloned().collect();
    for st in raw_deltas {
        let fname = st.relpath.strip_prefix("deltas/").unwrap_or(&st.relpath);
        if let Some((graph_id, _, _)) = parse_delta_filename(fname) {
            inv.delta_files
                .entry(graph_id.to_string())
                .or_default()
                .push(st);
        } else {
            inv.malformed_deltas.push(st.clone());
            let matched = known_ids
                .iter()
                .filter(|s| fname.starts_with(&format!("{s}__")))
                .max_by_key(|s| s.len())
                .cloned();
            if let Some(gid) = matched {
                inv.delta_files.entry(gid).or_default().push(st);
            } else if let Some((gid, _)) = fname.split_once("__") {
                inv.delta_files
                    .entry(gid.to_string())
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
    let archive_lines: Vec<String> = inv.archive_files.iter().map(FileStat::fingerprint_key).collect();
    let archive_hash = hash_lines(&archive_lines);

    let repo_meta_lines: Vec<String> = inv.all_files.iter().map(FileStat::fingerprint_key).collect();
    let repo_meta_hash = hash_lines(&repo_meta_lines);

    let mut all_ids: HashSet<String> = inv.graph_files.keys().cloned().collect();
    all_ids.extend(inv.delta_files.keys().cloned());
    let mut sorted_ids: Vec<String> = all_ids.into_iter().collect();
    sorted_ids.sort();

    let mut partition_hashes = BTreeMap::new();
    for gid in sorted_ids {
        let mut parts = vec![format!("schema|{schema_hash}")];
        if let Some(gf) = inv.graph_files.get(&gid) {
            parts.push(format!("graph|{}", gf.fingerprint_key()));
        }
        if let Some(deltas) = inv.delta_files.get(&gid) {
            for d in deltas {
                parts.push(format!("delta|{}", d.fingerprint_key()));
            }
        }
        partition_hashes.insert(gid, hash_lines(&parts));
    }

    let mut global_parts = vec![
        format!("compiler|{COMPILER_VERSION}"),
        format!("schema|{schema_hash}"),
        format!("index|{index_hash}"),
        format!("archive|{archive_hash}"),
        format!("repo_meta|{repo_meta_hash}"),
    ];
    for (gid, h) in &partition_hashes {
        global_parts.push(format!("part|{gid}|{h}"));
    }
    let global_hash = hash_lines(&global_parts);

    RepoFingerprint {
        compiler_version: COMPILER_VERSION.to_string(),
        schema_hash,
        index_hash,
        archive_hash,
        repo_meta_hash,
        partition_hashes,
        global_hash,
    }
}

pub fn diff_manifest(current: &RepoFingerprint, prev: Option<&RepoFingerprint>) -> CacheDiff {
    let Some(cached) = prev else {
        return CacheDiff {
            full_rebuild: true,
            dirty_partitions: current.partition_hashes.keys().cloned().collect(),
            deleted_partitions: HashSet::new(),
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
            dirty_partitions: current.partition_hashes.keys().cloned().collect(),
            deleted_partitions: HashSet::new(),
            index_dirty: true,
            archive_dirty: true,
            repo_meta_dirty: true,
        };
    }

    let dirty_partitions: HashSet<String> = current
        .partition_hashes
        .iter()
        .filter(|(gid, h)| cached.partition_hashes.get(*gid) != Some(*h))
        .map(|(gid, _)| gid.clone())
        .collect();

    let deleted_partitions: HashSet<String> = cached
        .partition_hashes
        .keys()
        .filter(|gid| !current.partition_hashes.contains_key(*gid))
        .cloned()
        .collect();

    CacheDiff {
        full_rebuild: false,
        dirty_partitions,
        deleted_partitions,
        index_dirty: cached.index_hash != current.index_hash,
        archive_dirty: cached.archive_hash != current.archive_hash,
        repo_meta_dirty: cached.repo_meta_hash != current.repo_meta_hash,
    }
}
