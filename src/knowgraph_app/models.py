"""Pydantic v2 compile-time models and schema v1.1.1 constants."""

from __future__ import annotations

import re
from typing import Any, Literal

from pydantic import BaseModel, ConfigDict, Field, ValidationError, field_validator

# Canonical schema v1.1.1 defaults (overridden dynamically when schema.json adds new types)
DEFAULT_NODE_TYPES: tuple[str, ...] = (
    "person",
    "org",
    "concept",
    "method",
    "tool",
    "dataset",
    "compound",
    "source",
    "event",
    "location",
    "claim",
)

DEFAULT_DIRECTED_EDGE_TYPES: frozenset[str] = frozenset(
    {
        "uses",
        "supports",
        "failed_because",
        "supersedes",
        "part_of",
        "produced_by",
        "causes",
        "applies_to",
    }
)

DEFAULT_SYMMETRIC_EDGE_TYPES: frozenset[str] = frozenset(
    {
        "contradicts",
        "isomorphic_to",
        "related_to",
        "interacts_with",
        "alternative_to",
        "same_as_candidate",
    }
)

DEFAULT_EDGE_TYPES: frozenset[str] = DEFAULT_DIRECTED_EDGE_TYPES | DEFAULT_SYMMETRIC_EDGE_TYPES

DEFAULT_ALLOWED_STATUSES: frozenset[str] = frozenset(
    {"active", "superseded", "retracted", "disputed"}
)
DEFAULT_ALLOWED_CONFLICT_STATUSES: frozenset[str] = frozenset(
    {"open", "resolved", "dismissed"}
)
DEFAULT_ALLOWED_CONFLICT_KINDS: frozenset[str] = frozenset(
    {"contradiction", "entity_ambiguity", "delta_collision"}
)
DEFAULT_ALLOWED_POLARITY: frozenset[str] = frozenset({"asserted", "refuted"})
DEFAULT_ALLOWED_DELTA_OPS: frozenset[str] = frozenset(
    {
        "add_node",
        "update_node",
        "add_edge",
        "update_edge",
        "supersede_edge",
        "retract_edge",
        "flag_conflict",
        "resolve_conflict",
    }
)
DEFAULT_ALLOWED_AUDIT_STATUSES: frozenset[str] = frozenset({"alive", "dead", "uncertain"})
DEFAULT_ALLOWED_DEATH_TYPES: frozenset[str] = frozenset({"fundamental", "circumstantial"})
DEFAULT_EVIDENCE_TIERS: frozenset[str] = frozenset(
    {
        "primary_empirical",
        "tool_output",
        "secondary_consensus",
        "inference",
        "user_assertion",
    }
)

DEFAULT_ALLOWED_MIMES: frozenset[str] = frozenset(
    {"application/json", "application/x-ndjson", "application/jsonl"}
)
DEFAULT_FORBIDDEN_MIMES: frozenset[str] = frozenset(
    {"application/vnd.google-apps.document", "text/plain"}
)

DEFAULT_CHAR_CAPS: dict[str, int] = {
    "meta_summary": 280,
    "node_summary": 180,
    "property_string": 240,
    "conflict_note": 240,
    "delta_reason": 180,
}

DEFAULT_PARTITION_LIMITS: dict[str, int] = {
    "soft_max_records": 350,
    "soft_max_bytes": 153600,
    "compaction_delta_threshold": 5,
}

SLUG_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_\-]*$")
NODE_ID_RE = re.compile(r"^[a-z][a-z0-9_]*:[a-z0-9][a-z0-9_]*$")
EDGE_ID_RE = re.compile(r"^edge:.+__.+__.+__\d{4}-\d{2}-\d{2}(_\d+)?$")
CONFLICT_ID_RE = re.compile(r"^conflict:[a-z0-9][a-z0-9_]*$")
XREF_RE = re.compile(r"^xref:[a-z0-9][a-z0-9_\-]*:[a-z][a-z0-9_]*:[a-z0-9][a-z0-9_]*$")
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
ISO_UTC_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$")
# Match standalone LLM-STE cross-record aliases (`::alias` or `alias::` bounded by
# whitespace/quotes/parens/punct/EOL) without false-positiving on C++/Rust namespaces
# (`std::vector`) or SQL casts (`x::int`).
CROSS_RECORD_ALIAS_RE = re.compile(
    r"(?:(?:^|[\s(\[{\"'/;,])::[A-Za-z0-9_]+|\b[A-Za-z0-9_]+::(?=$|[\s.,;\)\]}\"'!?]))"
)
DELTA_FILENAME_RE = re.compile(
    r"^(?P<slug>[a-z0-9][a-z0-9_\-]*)__(?P<ts>\d{8}T\d{6}Z)__(?P<actor>[a-z0-9_\-]+)\.jsonl$"
)
ARCHIVE_FILENAME_RE = re.compile(
    r"^(?P<stem>.+?)__archived_(?P<ts>\d{8}T\d{6}Z)(?:\.(?P<ext>[^.]+))?$"
)


class GraphMetaRecord(BaseModel):
    model_config = ConfigDict(extra="allow")

    record_type: Literal["_meta"] = "_meta"
    schema_version: str = "1.1.1"
    graph_id: str
    title: str
    domain: str = ""
    summary: str = ""
    node_count: int = 0
    edge_count: int = 0
    conflict_count: int = 0
    open_questions: list[str] = Field(default_factory=list)
    created_at: str = ""
    updated_at: str = ""
    source_chats: list[str] = Field(default_factory=list)
    tags: list[str] = Field(default_factory=list)


class NodeRecord(BaseModel):
    model_config = ConfigDict(extra="allow")

    record_type: Literal["node"] = "node"
    id: str
    type: str
    label: str
    summary: str
    aliases: list[str] = Field(default_factory=list)
    properties: dict[str, Any] = Field(default_factory=dict)
    source: str
    confidence: float = Field(ge=0.0, le=1.0)
    evidence_tier: str
    valid_from: str
    valid_to: str | None = None
    recorded_at: str
    updated_at: str | None = None
    status: str = "active"


class EdgeRecord(BaseModel):
    model_config = ConfigDict(extra="allow")

    record_type: Literal["edge"] = "edge"
    id: str
    src: str
    rel: str
    dst: str
    polarity: str = "asserted"
    properties: dict[str, Any] = Field(default_factory=dict)
    source: str
    confidence: float = Field(ge=0.0, le=1.0)
    evidence_tier: str
    valid_from: str
    valid_to: str | None = None
    recorded_at: str
    updated_at: str | None = None
    status: str = "active"
    superseded_by: str | None = None


class ConflictRecord(BaseModel):
    model_config = ConfigDict(extra="allow")

    record_type: Literal["conflict"] = "conflict"
    id: str
    kind: str
    refs: list[str] = Field(default_factory=list)
    note: str
    source: str
    status: str = "open"
    created_at: str
    resolved_at: str | None = None
    resolution_note: str | None = None
    resolved_by: str | None = None


class DeltaMetaRecord(BaseModel):
    model_config = ConfigDict(extra="allow")

    record_type: Literal["_delta_meta"] = "_delta_meta"
    schema_version: str = "1.1.1"
    target_graph: str
    created_at: str
    actor: str = "user"
    source_chat: str = ""
    summary: str = ""


class DeltaOpRecord(BaseModel):
    model_config = ConfigDict(extra="allow")

    record_type: Literal["delta"] = "delta"
    op: str
    target_id: str
    data: dict[str, Any] = Field(default_factory=dict)
    reason: str
    source: str
    ts: str

    @field_validator("op")
    @classmethod
    def _validate_op(cls, v: str) -> str:
        if v not in DEFAULT_ALLOWED_DELTA_OPS:
            raise ValueError(f"Unsupported delta op: {v}")
        return v


_MODEL_BY_TYPE: dict[str, type[BaseModel]] = {
    "_meta": GraphMetaRecord,
    "node": NodeRecord,
    "edge": EdgeRecord,
    "conflict": ConflictRecord,
    "_delta_meta": DeltaMetaRecord,
    "delta": DeltaOpRecord,
}


def validate_record_model(record_type: str, data: dict[str, Any]) -> list[str]:
    """Run Pydantic v2 compile-time validation and return concise error strings."""
    model_cls = _MODEL_BY_TYPE.get(record_type)
    if model_cls is None:
        return []
    try:
        model_cls.model_validate(data)
        return []
    except ValidationError as exc:
        out: list[str] = []
        for err in exc.errors():
            loc = ".".join(str(p) for p in err.get("loc", ()))
            out.append(f"{loc}: {err.get('msg', 'invalid')}" if loc else str(err.get("msg", "invalid")))
        return out


class DeltaDraftRequest(BaseModel):
    """Input payload for Read-Only Delta Draft Studio validation & preview."""

    target_graph: str
    actor: Literal["user", "gemini", "script"] = "user"
    source_chat: str = "knowgraph-app:delta-studio"
    summary: str
    ops: list[dict[str, Any]] = Field(default_factory=list)
    auto_canonicalize_symmetric: bool = True
