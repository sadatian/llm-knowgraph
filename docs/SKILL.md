---
name: knowledge-graph
description: Create, update, query, and audit compact JSONL labeled property knowledge graphs in knowledge-graphs/. Use when the user asks to save/build/update/query a knowledge graph, persist entities/edges/claims across chats, log evaluation findings, or run diagnostics.
---

# knowledge-graph (v3.0.0 | Schema v2.0.0)

## 0. Storage Layout & Hard Rules

- **Layout:** Root `knowledge-graphs/` contains:
  - `schema.json` (single ontology source of truth; additive-only)
  - `index.json` (optional derived catalog summary; partitions are always authoritative)
  - `graphs/<graph_id>.jsonl` (authoritative partition file: `_meta`, `node`, `edge`, `conflict`)
  - `archive/<stem>__archived_<YYYYMMDDTHHMMSSZ>.<ext>` (historical read-only snapshots)
  - *(Legacy read-only compatibility)* `deltas/<graph_id>__<YYYYMMDDTHHMMSSZ>__<actor>.jsonl` — KnowGraph v5.0 automatically merges legacy delta logs read-only at load time. New writes update `graphs/<graph_id>.jsonl` directly (archiving the previous snapshot into `archive/` first on append-only stores like Google Drive).
- **MIME Policy:** Strictly `application/json` (`.json`), `application/x-ndjson` (`.jsonl`), or `application/jsonl` (`.jsonl`). Never store JSON/JSONL as `text/plain` or Google Docs.
- **ID Conventions:**
  - Graph partition (`graph_id`): `<lowercase_slug>` (`[a-z0-9][a-z0-9_-]*`)
  - Node: `<type>:<lowercase_snake_case_slug>` (e.g., `method:lightgbm`, `compound:ahk_cu`)
  - Edge: `edge:<src>__<rel>__<dst>__<YYYY-MM-DD>` (append `_2`, `_3` for parallel distinct claims)
  - Conflict: `conflict:<lowercase_snake_case_slug>`
  - Cross-graph link: `xref:<graph_id>:<node_id>` inside `properties.xrefs`
- **Source of Truth:** If `index.json` disagrees with `graphs/*.jsonl`, trust `graphs/*.jsonl` (plus any legacy `deltas/` auto-merged at load time). Never silently delete contradicted facts — record supersession or conflict explicitly.
- **Bitemporal Provenance:** Every `node` and `edge` MUST include `source`, `confidence` (`0.0`–`1.0`), `evidence_tier`, `valid_from` (real Gregorian `YYYY-MM-DD`), `recorded_at` (ISO-8601 UTC), and `status`.
- **Self-Contained Concise Text:** Every JSONL line must decode standalone without external legends or cross-record `::` aliases.
  - Character caps: `_meta.summary <= 280`, `node.summary <= 180`, `properties.* <= 240`, `conflict.note <= 240`.

## 1. Labeled Property Graph Design Rules

1. **Property vs. Node:** Keep scalar attributes, measurements, and external IDs (`doi`, `cas`, `url`, `repo`, `version`) inside `properties`. Promote to a `node` when an entity participates in >=2 edges, carries independent provenance/lifecycle, or is a reusable concept.
2. **Qualified Edges vs. N-ary Reification:**
   - *2-entity fact:* Put qualifiers (`conditions`, `quantifiers`, `mechanism`, `scope`, `evidence_excerpt`) on edge `properties`.
   - *3+-entity fact:* Reify into a `claim` or `event` node connected with typed predicates (`uses`, `applies_to`, `causes`, `supports`, `failed_because`).
3. **Avoid Supernodes & Generic `related_to`:** Use specific predicates. `related_to` is a last resort and requires `properties.relation_detail`.
4. **Directionality & Symmetric Canonicalization:**
   - *Directed (`src -> dst`):* `uses`, `supports`, `failed_because`, `supersedes`, `part_of`, `produced_by`, `causes`, `applies_to`.
   - *Symmetric (`src < dst` lexicographical UTF-8 order, no self-loops):* `contradicts`, `analogous_to` *(legacy alias: `isomorphic_to`)*, `related_to`, `interacts_with`, `alternative_to`, `same_as_candidate`.
5. **Open-World Assumption (OWA) & Negative Knowledge:** Missing edge = unrecorded, not false. Encode falsified hypotheses with `polarity: "refuted"` and `evidence_excerpt`. Track open unknowns in `_meta.open_questions`.
6. **Partition Sizing:** Split very large domains into subdomains linked via `properties.xrefs` when convenient for Drive/GitHub downloads. KnowGraph v5 handles 50,000+ nodes in-memory via compact SoA + LZ4 slabs with zero external database.

## 2. JSONL Record Specs (UTF-8, LF, 1 JSON object/line)

- **Line 1 (`_meta`):** `{"record_type":"_meta","schema_version":"2.0.0","graph_id":"<id>","title":"<str>","domain":"<str>","summary":"<=280","node_count":0,"edge_count":0,"conflict_count":0,"open_questions":[],"created_at":"<ISO>","updated_at":"<ISO>","source_chats":[],"tags":[]}`
- **Node:** `{"record_type":"node","id":"<node_id>","type":"<node_type>","label":"<str>","summary":"<=180","aliases":[],"properties":{},"source":"<str>","confidence":0.9,"evidence_tier":"<tier>","valid_from":"<YYYY-MM-DD>","valid_to":null,"recorded_at":"<ISO>","updated_at":"<ISO>","status":"active"}`
  - `node_type`: `person|org|concept|method|tool|dataset|compound|source|event|location|claim`
  - Standard properties: `external_ids`, `xrefs`, `metrics` (`[{name,value,unit,conditions}]`), optional domain properties (`audit_status`, `death_type`, etc.).
- **Edge:** `{"record_type":"edge","id":"<edge_id>","src":"<node_id>","rel":"<predicate>","dst":"<node_id>","polarity":"asserted","properties":{},"source":"<str>","confidence":0.85,"evidence_tier":"<tier>","valid_from":"<YYYY-MM-DD>","valid_to":null,"recorded_at":"<ISO>","updated_at":"<ISO>","status":"active","superseded_by":null}`
  - `polarity`: `asserted|refuted`
  - Standard properties: `conditions`, `quantifiers`, `mechanism`, `scope`, `evidence_excerpt`, `holds_where`, `breaks_where` (for `analogous_to` / legacy `isomorphic_to`), `relation_detail` (required for `related_to`).
- **Conflict:** `{"record_type":"conflict","id":"conflict:<slug>","kind":"contradiction|entity_ambiguity|legacy_delta_collision","refs":["<id1>","<id2>"],"note":"<=240","source":"<str>","status":"open","created_at":"<ISO>","resolved_at":null,"resolution_note":null,"resolved_by":null}`
- **Enums:**
  - `status`: `active|superseded|retracted|disputed`
  - `conflict.status`: `open|resolved|dismissed`
  - `evidence_tier`: `primary_empirical|tool_output|secondary_consensus|inference|user_assertion`

## 3. Calibrated Confidence Scale

| Band | Meaning | Expected Evidence Tiers |
| :--- | :--- | :--- |
| `0.90–1.00` | Verified primary study, clinical trial, or direct tool/code output | `primary_empirical`, `tool_output` |
| `0.70–0.89` | Strong secondary consensus or reproducible result | `secondary_consensus`, `primary_empirical`, `tool_output` |
| `0.40–0.69` | Plausible hypothesis, partial evidence, or bounded inference | `inference`, `secondary_consensus`, `user_assertion` |
| `0.00–0.39` | Speculative, unverified, anecdotal, or preliminary | `inference`, `user_assertion` |

KnowGraph diagnostics flag miscalibration (for example, `user_assertion` or `inference` scored `>= 0.90`, or `primary_empirical` missing `source`).

## 4. Diagnostics & Network Science Checks

KnowGraph v5 automatically reports:
- Structural hygiene: parse errors, missing required fields, invalid Gregorian dates, `valid_from > valid_to`, invalid enums, confidence out of `[0, 1]`, character caps, forbidden `::` aliases, orphan nodes, dangling edges, non-canonical symmetric edges (`src >= dst`), `related_to` missing `relation_detail`, duplicate labels within type, index drift, MIME violations.
- Epistemic checks: opposing active `asserted` vs `refuted` edges on `(src, rel, dst)`, unflagged `contradicts` edges, supersession cycles & dangling `superseded_by`, causal/containment cycles (`causes`, `part_of`, `supersedes`), and confidence/evidence-tier calibration anomalies.
- Network science metrics: directed confidence-weighted PageRank, Louvain community detection & modularity $Q$, Brandes betweenness centrality, Tarjan bridges/articulation points, WCC/SCC, Watts-Strogatz clustering & triangle counts.
- Legacy delta compatibility: if `deltas/*.jsonl` files exist from Schema v1.1/v1.2, all 8 legacy operations (`add_node`, `update_node`, `add_edge`, `update_edge`, `supersede_edge`, `retract_edge`, `flag_conflict`, `resolve_conflict`) are merged deterministically read-only at ingest time sorted by UTC epoch + filename.
