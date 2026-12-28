---
name: knowledge-graph
description: Create, update, query, compact, and audit LLM-optimized JSONL labeled property knowledge graphs in Google Drive folder knowledge-graphs. Use when the user asks to save/build/update/query a knowledge graph, persist entities/edges/claims across chats, log idea-audit findings, or run compaction/hygiene checks.
---

# knowledge-graph-drive (v2.1.0 | Schema v1.2.0 | Standalone)

## 0. Storage, Drive Choreography & Hard Rules

  - **LAYOUT:** Root `knowledge-graphs/` contains `schema.json` (single Drive source of truth; additive-only; no separate README files), `index.json` (derived cache), `graphs/<slug>.jsonl` (canonical GRAPH), `deltas/<slug>__<YYYYMMDDTHHMMSSZ>__<actor>.jsonl` (immutable DELTA; `<actor>`=`gemini|user|script`), `archive/<stem>__archived_<YYYYMMDDTHHMMSSZ>.<ext>`.
  - **RULE_MIME:** Strictly `application/json` (`.json`), `application/x-ndjson` (`.jsonl`), or `application/jsonl` (`.jsonl`, Drive native upload MIME). NEVER use `text/plain` or Google Docs (`application/vnd.google-apps.document`). Generate JSON/JSONL files in Python and upload via `drive:upload_file` (or raw UTF-8 create) and verify returned `mimeType != application/vnd.google-apps.document`.
  - **RULE_DRIVE_REPLACE (Archive-Before-Replace):** Drive does not overwrite by filename. Before replacing any file (`graphs/<slug>.jsonl`, `index.json`, `schema.json`), move old file into `archive/` with `__archived_<YYYYMMDDTHHMMSSZ>` suffix FIRST, then upload new file.
  - **RULE_IDS:**
      - Node: `<type>:<lowercase_snake_case_slug>` (eg `method:lightgbm`, `compound:ahk_cu`).
      - Edge: `edge:<src>__<rel>__<dst>__<YYYY-MM-DD>` (append `_2`, `_3` only for distinct parallel claims).
      - Conflict: `conflict:<lowercase_snake_case_slug>`.
      - Cross-graph link: `xref:<graph_id>:<node_id>` in `properties.xrefs`.
  - **RULE_TRUTH:** If `index.json` disagrees w/ `graphs/`, trust `graphs/` + `_meta` + uncompacted `deltas/`. Never delete or overwrite contradicted facts.
  - **RULE_PROVENANCE (Bitemporal):** Every `node` & `edge` MUST include `source` (URL, doc ID, or chat ID), `confidence` (`0.0`-`1.0`), `evidence_tier`, `valid_from` (`YYYY-MM-DD`, world time), `recorded_at` (`ISO-8601 UTC`, transaction time), `status`.
  - **RULE_STYLE (Self-Contained Compression + Anti-Bloat):** Compress all text fields (`summary`, `properties.*` strings, `conflict.note`, `delta.reason`, `_meta.open_questions`) per **Section 8**. Every JSONL line must decode standalone without external legends or cross-record `::` aliases. Never paste long narrative prose—cite external doc/URL in `source`.
      - Char caps: `_meta.summary <=280`, `node.summary <=180`, `properties.* <=240`, `conflict.note <=240`, `delta.reason <=180`.

## 1. LPG Design Rules of Thumb (RoT)

1.  **Property vs. Node:** Store scalar attributes, measurements, and external IDs (`doi`, `cas`, `url`, `repo`, `version`) inside `properties`. Promote to a `node` iff entity participates in >=2 edges, carries independent provenance/lifecycle, or represents a reusable domain entity/failure mode.
2.  **Qualified Edges vs. N-ary Reification:**
      - *2-entity fact:* Put qualifiers (`conditions`, `quantifiers`, `mechanism`, `scope`, `evidence_excerpt`) directly on edge `properties` (avoid extra hops).
      - *3+-entity fact* (eg Method X achieves Metric Y on Dataset Z under Regime W, or Compound A + B trigger Failure C at pH>5): Reify into a `claim` or `event` node linked via typed edges (`uses`, `applies_to`, `causes`, `supports`, `failed_because`).
3.  **Supernode & `related_to` Guard:** Do NOT wire every node to broad hub concepts (eg `concept:machine_learning`). Use specific predicates; `related_to` is last resort and MUST include `properties.relation_detail`.
4.  **Directionality & Symmetric Canonicalization:**
      - *Directed (`src -> dst`):* `uses` (consumer->dep), `supports` (evidence->claim/method), `failed_because` (approach->failure_mode), `supersedes` (newer->older), `part_of` (part->whole), `produced_by` (artifact->creator/process), `causes` (cause->effect), `applies_to` (claim/method->target/regime).
      - *Symmetric (`src < dst` lexicographical UTF-8 order mandatory):* `contradicts`, `isomorphic_to`, `related_to`, `interacts_with`, `alternative_to`, `same_as_candidate`.
5.  **Open-World Assumption (OWA) & Negative Knowledge:** Missing edge = unrecorded, NOT false. Record disproved relations explicitly via edge `polarity: "refuted"` + `evidence_excerpt`. Track unresolved unknowns in `_meta.open_questions` (array of compressed strings per Section 8).
6.  **Partition Ceiling:** Keep each `graphs/<slug>.jsonl` <=350 records AND <=150 KB (Drive downloads full files). When exceeded, split by subdomain into a new `<slug>` and connect boundary entities via `properties.xrefs`.

## 2. JSONL Record Specs (1 JSON object/line, UTF-8, LF, no trailing comma)

  - **GRAPH line 1 (`_meta`):** `{"record_type":"_meta","schema_version":"1.2.0","graph_id":"<slug>","title":"<str>","domain":"<str>","summary":"<s8<=280>","node_count":0,"edge_count":0,"conflict_count":0,"open_questions":[],"created_at":"<ISO>","updated_at":"<ISO>","source_chats":[],"tags":[]}`
  - **Node:** `{"record_type":"node","id":"<node_id>","type":"<node_type>","label":"<str>","summary":"<s8<=180>","aliases":[],"properties":{},"source":"<str>","confidence":0.9,"evidence_tier":"<tier>","valid_from":"<YYYY-MM-DD>","valid_to":null,"recorded_at":"<ISO>","updated_at":"<ISO>","status":"active"}`
      - `node_type`: `person|org|concept|method|tool|dataset|compound|source|event|location|claim`.
      - Standard `properties`: `external_ids` (`{doi,cas,url,repo,version}`), `xrefs` (`["xref:<graph_id>:<node_id>"]`), `audit_status` (`alive|dead|uncertain`), `death_type` (`fundamental|circumstantial`), `metrics` (`[{name,value,unit,conditions}]`).
  - **Edge:** `{"record_type":"edge","id":"<edge_id>","src":"<node_id>","rel":"<edge_type>","dst":"<node_id>","polarity":"asserted","properties":{},"source":"<str>","confidence":0.85,"evidence_tier":"<tier>","valid_from":"<YYYY-MM-DD>","valid_to":null,"recorded_at":"<ISO>","updated_at":"<ISO>","status":"active","superseded_by":null}`
      - `polarity`: `asserted|refuted`.
      - Standard `properties`: `conditions`, `quantifiers` (`[{metric,value,unit,range}]`), `mechanism`, `scope`, `evidence_excerpt`, `holds_where`, `breaks_where`, `relation_detail`.
  - **Conflict:** `{"record_type":"conflict","id":"conflict:<slug>","kind":"contradiction|entity_ambiguity|delta_collision","refs":["<id1>","<id2>"],"note":"<s8<=240>","source":"<str>","status":"open","created_at":"<ISO>","resolved_at":null,"resolution_note":null,"resolved_by":null}`
  - **DELTA line 1 (`_delta_meta`):** `{"record_type":"_delta_meta","schema_version":"1.2.0","target_graph":"<slug>","created_at":"<ISO>","actor":"gemini","source_chat":"<id>","summary":"<s8<=180>"}`
  - **DELTA op:** `{"record_type":"delta","op":"add_node|update_node|add_edge|update_edge|supersede_edge|retract_edge|flag_conflict|resolve_conflict","target_id":"<id>","data":{},"reason":"<s8<=180>","source":"<str>","ts":"<ISO>"}`
  - **Enums:** `status`: `active|superseded|retracted|disputed`; `conflict.status`: `open|resolved|dismissed`; `evidence_tier`: `primary_empirical|tool_output|secondary_consensus|inference|user_assertion`.

## 3. Pre-Write Completeness Gate (Run Before Every Graph/Delta Write)

Extract all 6 dimensions from source context before emitting JSONL:

1.  **Entities + Identity:** Canonical `id`, `aliases`, 1-line compressed `summary` (Section 8), `properties.external_ids`.
2.  **Exact Quantities:** Numbers, units, ratios, thresholds, CI/ranges -> `quantifiers`/`metrics`.
3.  **Mechanisms & Failure Modes:** Causal chains (`causes`, `uses`) & failure boundaries (`failed_because`, `properties.mechanism`).
4.  **Operating Envelopes & Trade-offs:** `conditions`, `scope`, competing options (`alternative_to`), cross-domain transfers (`isomorphic_to` w/ `holds_where` + `breaks_where`).
5.  **Reified Decisions & Benchmarks:** 3+-factor experiments/decisions -> `claim`/`event` nodes w/ rationale.
6.  **Negative Knowledge & Gaps:** Falsified hypotheses -> `polarity:"refuted"`; unresolved gaps -> `_meta.open_questions`.

## 4. Read & Query Protocol

1.  Locate `knowledge-graphs/`; read `index.json` + `schema.json`.
2.  Select 1-2 relevant `<slug>`s (fallback: list `graphs/` if `index.json` has 0 matches or looks stale).
3.  Load selected GRAPH(s) + all uncompacted `deltas/<slug>__*.jsonl` sorted by `(_delta_meta.created_at ASC, filename ASC)`.
4.  Fold DELTAs in memory using Section 6 rules before answering.
5.  **Cross-graph `xref` hop:** If matched nodes carry `properties.xrefs` relevant to query, load target `<graph_id>` (1 hop max unless user asks deeper).
6.  If GRAPH exceeds context budget: read `_meta`, then filter lines matching target `id`, `type`, `label`, `aliases`, or 1-2 hop neighbors.
7.  Output MUST cite exact node/edge IDs + `source` + `evidence_tier` + `polarity`. Under OWA: if absent state `"no stored link"`; if `polarity:"refuted"` state `"stored as refuted"` + cite edge.

## 5. Write Protocol (Concurrency-Safe)

  - **NEW GRAPH:** Verify no overlapping `<slug>` exists; run Section 3 Completeness Gate; write `graphs/<slug>.jsonl` (verify `RULE_MIME`); compute exact `_meta` counts. Update `index.json` via `RULE_DRIVE_REPLACE` ONLY if no concurrent write is expected; else leave stale for compaction.
  - **EXISTING GRAPH:** NEVER overwrite `graphs/<slug>.jsonl`. Emit new `deltas/<slug>__<YYYYMMDDTHHMMSSZ>__<actor>.jsonl` (verify `RULE_MIME`).
  - **SCHEMA ALIGN:** Map to existing `schema.json` types first; place extra attributes in `properties`. Do NOT add top-level types without user approval + additive minor-version bump.
  - **ENTITY RESOLUTION:** Merge ONLY IF `type` matches AND context agrees (`confidence>=0.95`). Never merge on string similarity alone. If uncertain: keep separate nodes + emit `same_as_candidate` (`src<dst`) + `conflict` (`entity_ambiguity`).
  - **CONTRADICTION:**
      - Newer evidence replaces stale fact -> `supersede_edge` (`old.status="superseded"`, `old.valid_to=<date>`, `old.superseded_by=<new_id>`) + companion `add_edge`.
      - Both credible -> `update_edge` both to `status="disputed"` + `flag_conflict` (`contradiction`).
      - Resolving open conflict -> `resolve_conflict` (`data.status="resolved"|"dismissed"`, `reason`).
  - **IDEA-AUDIT MAPPING:** Dead idea -> `properties.audit_status="dead"`, `properties.death_type="fundamental|circumstantial"`, edge `failed_because` -> failure mode. Cross-domain transfer -> `isomorphic_to` (`src<dst`) w/ `properties.holds_where` + `properties.breaks_where`.

## 6. Deterministic Delta Fold & Compaction (On request OR >5 DELTAs per `<slug>` OR >350 records / 150 KB)

1.  Load `graphs/<slug>.jsonl` + all `deltas/<slug>__*.jsonl` sorted by `(_delta_meta.created_at ASC, filename ASC)`.
2.  Fold deterministically:
      - `add_node` / `add_edge`: insert if `id` absent; canonicalize `src<dst` on symmetric edges (and rewrite reversed `<src>__<rel>__<dst>` in `edge.id` when it matches the swapped endpoints); exact duplicate = no-op; differing payload on existing `id` = keep existing + emit `conflict` (`delta_collision`).
      - `update_node` / `update_edge`: deep-merge `properties`; set-union arrays (`aliases`, `tags`, `xrefs`); overwrite scalars; explicit `null` deletes optional property key (and clears prior collision tracking for that key); set `updated_at=delta.ts`. If two uncompacted deltas set different non-null values on same leaf -> keep latest by `(delta.ts, _delta_meta.created_at, filename)` + emit `conflict` (`delta_collision`) listing both values & delta filenames.
      - `supersede_edge`: set `status="superseded"`, `valid_to=data.valid_to` (default `date(delta.ts)`), `superseded_by=data.new_edge_id`, `updated_at=delta.ts`.
      - `retract_edge`: set `status="retracted"`, `valid_to=data.valid_to`, `updated_at=delta.ts`, `properties.retraction_reason=delta.reason`.
      - `flag_conflict`: add conflict (`status="open"`).
      - `resolve_conflict`: set `status=data.status` (`resolved|dismissed`), `resolved_at=delta.ts`, `resolution_note=delta.reason`, `resolved_by=delta.source`.
3.  Recompute `_meta` (`node_count`, `edge_count`, `conflict_count`, `updated_at`). If >350 records or >150 KB, propose subdomain split w/ `xrefs`.
4.  **Drive Archive-Before-Replace:** Move old `graphs/<slug>.jsonl` (if non-empty) + all processed DELTAs into `archive/` w/ `__archived_<YYYYMMDDTHHMMSSZ>` suffix.
5.  Upload compacted `graphs/<slug>.jsonl` (verify `RULE_MIME`).
6.  Archive old `index.json`, then upload rebuilt `index.json` scanned from ALL `graphs/*.jsonl` `_meta` headers + file sizes.

## 7. Hygiene Audit Output

Report exact counts + IDs/filenames for:

  - Orphan nodes (0 incident edges) & dangling edges (`src`/`dst` missing)
  - Records missing required v1.1 fields (`summary`, `evidence_tier`, `recorded_at`, `polarity`, `source`, `confidence`, `valid_from`, `status`)
  - Non-canonical symmetric edges (`src > dst`) & `related_to` edges missing `properties.relation_detail`
  - Text fields exceeding char caps or containing `::` aliases
  - Open `conflict` records & `same_as_candidate` pairs
  - Duplicate `label`s within same `type`
  - Uncompacted DELTA backlog per `<slug>` & graphs exceeding 350 records or 150 KB
  - Drive hygiene: duplicate filenames in same folder or MIME violations outside `application/json`, `application/x-ndjson`, `application/jsonl`

## 8. Embedded Text Compression Spec (For All `<s8<=N>` JSONL Fields)

Compress text fields into maximally dense English that any frontier LLM decodes accurately with zero external legend:

1.  **Retain all facts:** Drop zero numbers, units, thresholds, constraints, versions, paths, URLs, material forms, or key action verbs (eg keep `adjust+verify`, not just `verify`).
2.  **Strip English glue & punctuation:** Cut articles (`a`, `an`, `the`), filler verbs (`is`, `are`, `was`, `should be`, `in order to`), politeness, repeated nouns, and droppable syntax words (`as long as`->`as long`). Drop periods, commas, and hyphens when meaning stays clear.
3.  **Collapse phrases to PascalCase:** Remove spaces inside multi-word phrases when clear (eg `High Context Contraction Approach`->`HighContextContractionApproach`).
4.  **No `::` aliases:** NEVER define or use `::` aliases inside JSONL records (every line must decode standalone).
5.  **Separate waits from branches:** Use `wait X->Y` when a step must wait for condition X before executing Y. Use `if X->Y` strictly for conditional branches that may skip Y.
6.  **Use established abbreviations (no trailing `.`):**
      - *General:* `config`->`cfg`, `environment`->`env`, `database`->`db`, `function`->`fn`, `parameter`->`param`, `repository`->`repo`, `message`->`msg`, `document`->`doc`, `directory`->`dir`, `maximum`->`max`, `minimum`->`min`, `average`->`avg`, `approximate`->`~`, `versus`->`vs`, `without`->`w/o`, `with`->`w/`, `between`->`btw`, `because`->`bc`, `example`->`eg`.
      - *Tech/versions:* compact contiguous tokens (`Python 3.12`->`py312`, `PySpark 3.5`->`pyspark35`, `constant variable`->`const`, `regular expression`->`regex`, `asynchronous`->`async`).
      - *Domain-specific:* standard in-context acronyms w/ `:` for variants (eg cosmetic: `HA`, `HA:HMW`, `HA:ULMW`, `MW`, `conc`, `w/w`; stats/ML: `SD`, `CI`, `RF`, `GBDT`).
7.  **Use universal symbols:** `->`, `=>`, `=`, `!=`, `<`, `<=`, `>`, `>=`, `|`, `:`, `;`, `AND`, `OR`, `NOT`.
8.  **Never invent unexplained abbreviations:** Keep the full word if ambiguous.
9.  **Keep exact literals verbatim:** Never alter URLs, file paths, IDs, code symbols, numbers, units, dates, or proper names.
10. **Self-check:** Confirm zero `::` aliases, no `wait` written as `if`, and unambiguous zero-context decoding for every token.
