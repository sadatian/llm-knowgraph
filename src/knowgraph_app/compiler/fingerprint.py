"""Hierarchical metadata fingerprinting & dirty-slug diffing (RULE_TRUTH compliant)."""

from __future__ import annotations

import hashlib
from dataclasses import dataclass, field
from typing import Any

from knowgraph_app import COMPILER_VERSION
from knowgraph_app.models import DELTA_FILENAME_RE
from knowgraph_app.storage.base import FileStat


def _hash_tuples(items: list[tuple[Any, ...]]) -> str:
    h = hashlib.sha256()
    for item in items:
        h.update(repr(item).encode("utf-8"))
        h.update(b"\n")
    return h.hexdigest()


@dataclass(slots=True)
class RepoInventory:
    """Categorized file inventory discovered from StorageBackend.list_files()."""

    all_files: list[FileStat]
    schema_file: FileStat | None = None
    index_file: FileStat | None = None
    graph_files: dict[str, FileStat] = field(default_factory=dict)
    delta_files: dict[str, list[FileStat]] = field(default_factory=dict)
    orphan_deltas: list[FileStat] = field(default_factory=list)
    malformed_deltas: list[FileStat] = field(default_factory=list)
    archive_files: list[FileStat] = field(default_factory=list)
    other_root_files: list[FileStat] = field(default_factory=list)


@dataclass(slots=True)
class RepoFingerprint:
    """Hierarchical content fingerprints for incremental cache invalidation."""

    compiler_version: str
    schema_hash: str
    index_hash: str
    archive_hash: str
    repo_meta_hash: str
    slug_hashes: dict[str, str]
    global_hash: str


@dataclass(slots=True)
class CacheDiff:
    """Result of comparing current RepoFingerprint against cached manifest.json."""

    full_rebuild: bool
    dirty_slugs: set[str]
    deleted_slugs: set[str]
    index_dirty: bool
    archive_dirty: bool
    repo_meta_dirty: bool

    @property
    def is_clean_hit(self) -> bool:
        return (
            not self.full_rebuild
            and not self.dirty_slugs
            and not self.deleted_slugs
            and not self.index_dirty
            and not self.archive_dirty
            and not self.repo_meta_dirty
        )


def scan_inventory(files: list[FileStat]) -> RepoInventory:
    """Partition raw FileStat list into schema, index, graphs, deltas, and archive."""
    inv = RepoInventory(all_files=sorted(files, key=lambda f: f.relpath))
    raw_deltas: list[FileStat] = []

    for st in inv.all_files:
        rel = st.relpath
        if rel == "schema.json":
            inv.schema_file = st
        elif rel == "index.json":
            inv.index_file = st
        elif rel.startswith("graphs/") and rel.endswith(".jsonl"):
            slug = rel[len("graphs/") : -len(".jsonl")]
            inv.graph_files[slug] = st
        elif rel.startswith("deltas/") and rel.endswith(".jsonl"):
            raw_deltas.append(st)
        elif rel.startswith("archive/"):
            inv.archive_files.append(st)
        elif "/" not in rel:
            inv.other_root_files.append(st)

    for st in raw_deltas:
        fname = st.relpath[len("deltas/") :]
        m = DELTA_FILENAME_RE.match(fname)
        if m:
            slug = m.group("slug")
            inv.delta_files.setdefault(slug, []).append(st)
        else:
            inv.malformed_deltas.append(st)
            # Fallback: split on "__" so data is still discoverable while audit flags the filename
            if "__" in fname:
                slug = fname.split("__", 1)[0]
                inv.delta_files.setdefault(slug, []).append(st)
            else:
                inv.orphan_deltas.append(st)

    for slug in inv.delta_files:
        inv.delta_files[slug].sort(key=lambda s: s.relpath)
    inv.archive_files.sort(key=lambda s: s.relpath)
    return inv


def compute_fingerprint(inv: RepoInventory) -> RepoFingerprint:
    """Compute per-slug and global hashes. Never relies solely on index.json (RULE_TRUTH)."""
    schema_hash = _hash_tuples(
        [inv.schema_file.fingerprint_tuple()] if inv.schema_file else [("missing_schema",)]
    )
    index_hash = _hash_tuples(
        [inv.index_file.fingerprint_tuple()] if inv.index_file else [("missing_index",)]
    )
    archive_hash = _hash_tuples([f.fingerprint_tuple() for f in inv.archive_files])
    repo_meta_hash = _hash_tuples([f.fingerprint_tuple() for f in inv.all_files])

    all_slugs = sorted(set(inv.graph_files.keys()) | set(inv.delta_files.keys()))
    slug_hashes: dict[str, str] = {}
    for slug in all_slugs:
        parts: list[tuple[Any, ...]] = [("schema", schema_hash)]
        if slug in inv.graph_files:
            parts.append(("graph",) + inv.graph_files[slug].fingerprint_tuple())
        for d in inv.delta_files.get(slug, []):
            parts.append(("delta",) + d.fingerprint_tuple())
        slug_hashes[slug] = _hash_tuples(parts)

    global_hash = _hash_tuples(
        [
            ("compiler", COMPILER_VERSION),
            ("schema", schema_hash),
            ("index", index_hash),
            ("archive", archive_hash),
            ("repo_meta", repo_meta_hash),
            *[("slug", s, h) for s, h in sorted(slug_hashes.items())],
        ]
    )
    return RepoFingerprint(
        compiler_version=COMPILER_VERSION,
        schema_hash=schema_hash,
        index_hash=index_hash,
        archive_hash=archive_hash,
        repo_meta_hash=repo_meta_hash,
        slug_hashes=slug_hashes,
        global_hash=global_hash,
    )


def diff_manifest(current: RepoFingerprint, cached_manifest: dict[str, Any] | None) -> CacheDiff:
    """Determine minimal set of dirty slugs between live scan and cached manifest."""
    if not cached_manifest:
        return CacheDiff(
            full_rebuild=True,
            dirty_slugs=set(current.slug_hashes.keys()),
            deleted_slugs=set(),
            index_dirty=True,
            archive_dirty=True,
            repo_meta_dirty=True,
        )

    if (
        cached_manifest.get("compiler_version") != current.compiler_version
        or cached_manifest.get("schema_hash") != current.schema_hash
    ):
        return CacheDiff(
            full_rebuild=True,
            dirty_slugs=set(current.slug_hashes.keys()),
            deleted_slugs=set(),
            index_dirty=True,
            archive_dirty=True,
            repo_meta_dirty=True,
        )

    cached_slugs: dict[str, str] = cached_manifest.get("slug_hashes") or {}
    dirty_slugs = {
        slug
        for slug, h in current.slug_hashes.items()
        if cached_slugs.get(slug) != h
    }
    deleted_slugs = set(cached_slugs.keys()) - set(current.slug_hashes.keys())
    index_dirty = cached_manifest.get("index_hash") != current.index_hash
    archive_dirty = cached_manifest.get("archive_hash") != current.archive_hash
    repo_meta_dirty = cached_manifest.get("repo_meta_hash") != current.repo_meta_hash

    return CacheDiff(
        full_rebuild=False,
        dirty_slugs=dirty_slugs,
        deleted_slugs=deleted_slugs,
        index_dirty=index_dirty,
        archive_dirty=archive_dirty,
        repo_meta_dirty=repo_meta_dirty,
    )
