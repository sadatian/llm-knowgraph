"""Streaming JSONL parser with 1-indexed line tracking and structured parse errors."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any

from knowgraph_app._json import loads


@dataclass(slots=True)
class ParsedRecord:
    """Single parsed JSONL record with exact provenance line number."""

    line_no: int
    data: dict[str, Any]


@dataclass(slots=True)
class ParseErrorItem:
    """Malformed JSONL line captured without crashing the compiler."""

    file: str
    line_no: int
    error: str
    raw_preview: str


@dataclass(slots=True)
class ParsedGraphFile:
    """Parsed canonical graphs/<slug>.jsonl file."""

    slug: str
    relpath: str
    size_bytes: int
    meta: ParsedRecord | None = None
    nodes: list[ParsedRecord] = field(default_factory=list)
    edges: list[ParsedRecord] = field(default_factory=list)
    conflicts: list[ParsedRecord] = field(default_factory=list)
    other_records: list[ParsedRecord] = field(default_factory=list)
    parse_errors: list[ParseErrorItem] = field(default_factory=list)


@dataclass(slots=True)
class ParsedDeltaFile:
    """Parsed deltas/<slug>__<ts>__<actor>.jsonl file."""

    slug: str
    filename: str
    relpath: str
    size_bytes: int
    meta: ParsedRecord | None = None
    ops: list[ParsedRecord] = field(default_factory=list)
    parse_errors: list[ParseErrorItem] = field(default_factory=list)

    @property
    def sort_key(self) -> tuple[str, str]:
        created_at = ""
        if self.meta and isinstance(self.meta.data.get("created_at"), str):
            created_at = self.meta.data["created_at"]
        return (created_at, self.filename)


def _strip_utf8_bom(raw: bytes) -> bytes:
    return raw[3:] if raw.startswith(b"\xef\xbb\xbf") else raw


def parse_json_bytes(raw: bytes, relpath: str) -> tuple[dict[str, Any] | None, ParseErrorItem | None]:
    """Parse a JSON object file (schema.json or index.json)."""
    raw = _strip_utf8_bom(raw)
    try:
        obj = loads(raw)
        if not isinstance(obj, dict):
            return None, ParseErrorItem(
                file=relpath,
                line_no=1,
                error=f"Expected JSON object, got {type(obj).__name__}",
                raw_preview=raw[:120].decode("utf-8", errors="replace"),
            )
        return obj, None
    except Exception as exc:
        return None, ParseErrorItem(
            file=relpath,
            line_no=1,
            error=str(exc),
            raw_preview=raw[:120].decode("utf-8", errors="replace"),
        )


def parse_graph_jsonl(slug: str, relpath: str, raw: bytes) -> ParsedGraphFile:
    """Stream-parse a canonical graph JSONL file with 1-indexed line tracking."""
    result = ParsedGraphFile(slug=slug, relpath=relpath, size_bytes=len(raw))
    for line_no, raw_line in enumerate(_strip_utf8_bom(raw).splitlines(), start=1):
        stripped = raw_line.strip()
        if not stripped:
            continue
        try:
            obj = loads(stripped)
        except Exception as exc:
            result.parse_errors.append(
                ParseErrorItem(
                    file=relpath,
                    line_no=line_no,
                    error=str(exc),
                    raw_preview=stripped[:140].decode("utf-8", errors="replace"),
                )
            )
            continue
        if not isinstance(obj, dict):
            result.parse_errors.append(
                ParseErrorItem(
                    file=relpath,
                    line_no=line_no,
                    error=f"Expected JSON object, got {type(obj).__name__}",
                    raw_preview=stripped[:140].decode("utf-8", errors="replace"),
                )
            )
            continue

        rec = ParsedRecord(line_no=line_no, data=obj)
        rtype = obj.get("record_type")
        if rtype == "_meta" and result.meta is None:
            result.meta = rec
        elif rtype == "node":
            result.nodes.append(rec)
        elif rtype == "edge":
            result.edges.append(rec)
        elif rtype == "conflict":
            result.conflicts.append(rec)
        else:
            result.other_records.append(rec)
    return result


def parse_delta_jsonl(slug: str, relpath: str, raw: bytes) -> ParsedDeltaFile:
    """Stream-parse an immutable delta JSONL file with 1-indexed line tracking."""
    filename = relpath.split("/")[-1]
    result = ParsedDeltaFile(slug=slug, filename=filename, relpath=relpath, size_bytes=len(raw))
    for line_no, raw_line in enumerate(_strip_utf8_bom(raw).splitlines(), start=1):
        stripped = raw_line.strip()
        if not stripped:
            continue
        try:
            obj = loads(stripped)
        except Exception as exc:
            result.parse_errors.append(
                ParseErrorItem(
                    file=relpath,
                    line_no=line_no,
                    error=str(exc),
                    raw_preview=stripped[:140].decode("utf-8", errors="replace"),
                )
            )
            continue
        if not isinstance(obj, dict):
            result.parse_errors.append(
                ParseErrorItem(
                    file=relpath,
                    line_no=line_no,
                    error=f"Expected JSON object, got {type(obj).__name__}",
                    raw_preview=stripped[:140].decode("utf-8", errors="replace"),
                )
            )
            continue

        rec = ParsedRecord(line_no=line_no, data=obj)
        rtype = obj.get("record_type")
        if rtype == "_delta_meta" and result.meta is None:
            result.meta = rec
        elif rtype == "delta":
            result.ops.append(rec)
        else:
            result.parse_errors.append(
                ParseErrorItem(
                    file=relpath,
                    line_no=line_no,
                    error=f"Unexpected record_type '{rtype}' in delta file",
                    raw_preview=stripped[:140].decode("utf-8", errors="replace"),
                )
            )
    return result
