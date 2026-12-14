---
status: draft
date: 2026-12-15
---

# Answers grounded in the company's own documents (document Q&A)

*(Draft — spec number assigned by the maintainer on approval.)*

## What

Let a signed-in person ask a question in their own words and get an answer grounded strictly in their workspace's own documents and chosen text records, with numbered inline citations linked directly to the exact source document, revision, and passage (page, sheet, or section). Every retrieval respects the caller's live workspace, company, and permission boundaries; every model call preserves today's PII masking (`blind` / `masked` / `full`) and prompt-injection fences; and indexing stays inside the workspace's own SurrealDB 3.3.5 database using the local embedding service by default.

## Why & research evidence

The 2026-11-29 competitor analysis of Harmona AI identified cited document Q&A as a large capability gap: buyers expect assistants to answer operational and policy questions from PDFs, Office files, and internal notes with clickable sources, permission-aware reads, and transparent AI credit metering. Unlike an overlay tool that pulls files from external drives, xlarge already holds the company's controlled documents, contracts, and business records inside one workspace database.

**Confirmed in today's tree (2026-12-15):**
- **Embedding runtime exists:** `xlarge-meaning` (`src/meaning`, ADR 0045) runs `ibm-granite/granite-embedding-97m-multilingual-r2` (384 dimensions, 512-token window, Apache-2.0, ~800 MB RSS on CPU) locally or via `--meaning-url`, with `Qwen3-Embedding-0.6B` optional.
- **Vectors exist only for help and record-to-record similarity:** `src/platform/src/help/` searches static module help articles in memory (ADR 0034), and `src/platform/src/similar.rs` (`meaning_vector`) embeds two short fields (`display`, `description`) of four record types (`partners`, `products`, `helpdesk`, `lab_samples`) via full-table Rust cosine scans for `<module>.similar`. Neither indexes document files, splits long text into passages, nor answers free-text questions with citations.
- **File text extraction is flat and capped:** `src/platform/src/extract.rs` already reads `.docx`, `.xlsx`, `.odt`, `.ods`, and `.pdf` (`zip`, `quick-xml`, `lopdf`) with hostile-file guards (`32 MiB`, `500` PDF pages, `8,000` PDF objects, `2 s` cap), but flattens output into a single `8,000`-character `attachment.words` string (`FULLTEXT ANALYZER xlarge_search BM25`), losing page/sheet/section offsets and truncating long documents. Plain `.txt`, `.md`, and `.csv` files are not extracted, and scanned PDFs (no text layer) have no OCR.

## Design

### 1. Scope: what is indexed per workspace
- **Phase 1 — `documents` module:** Active `document` rows (`state = 'active'`, current `revision` only: title, note, category, and attached file bytes) plus `contract` metadata and linked document text. Superseded `document_revision` rows and `recalled` documents are excluded from default Q&A (recalled docs remain searchable only when a caller with `documents.read` explicitly toggles "include recalled", clearly badged as recalled).
- **Phase 2 — chosen workspace records:** Modules opt in via `module.toml` (`[[answerable]]` declaring table, text fields, read permission, and optional special-category flag), starting with `helpdesk` knowledge-base articles, `qms` procedures/CAPA, and record `notes`. Structured numeric/ledger tables (`invoice`, `stock`, `payroll`) stay on `report.run` and module actions (ADR 0015), never RAG.
- **Extraction & chunking:** Extend `src/platform/src/extract.rs` to return structured spans (`page` for PDF, `sheet` + row range for XLSX/ODS, `heading` / paragraph index for DOCX/ODT/MD/TXT/CSV) with the same hostile-file guards and a higher per-file text budget (e.g. `250,000` chars / `200` chunks max). Split on heading/paragraph/sentence boundaries into ~350-token chunks (~1,200–1,500 chars, ~50-token overlap) so every chunk fits inside `xlarge-meaning`'s `512`-token `LONGEST` ceiling without silent truncation.

### 2. Index choice: SurrealDB 3.3.5 in-workspace vs. separate vector store
**Decision: stay in SurrealDB 3.3.5**, storing chunks in a `SCHEMAFULL` `document_chunk` table inside each workspace database, with both a SurrealDB HNSW vector index (`DEFINE INDEX ... HNSW DIMENSION 384 DIST COSINE`) and `FULLTEXT ANALYZER xlarge_search BM25` on chunk text, fused in Rust via Reciprocal Rank Fusion (RRF).

| Store | Keeps "a tenant is a database" (ADR 0017) | Ops / Harbor / backup / erasure | Retrieval trade-off |
|---|---|---|---|
| **SurrealDB 3.3.5 (`document_chunk` + HNSW + BM25)** *(chosen)* | **Yes** — zero cross-tenant index, covered by `tenant_boundary.rs` | Zero new service; single binary/compose; erasure deletes in one workspace DB | HNSW pins vector dimension and can under-return `k` under narrow `WHERE` filters (post-filter starvation); graph sits in SurrealDB RAM per open workspace |
| Separate store (Qdrant / pgvector / Milvus) | **No** — breaks ADR 0017; customer embeddings leave workspace DBs | Second daemon, second auth/backup/erasure path, harder self-hosting | Better native pre-filtered ANN and horizontal scale past 100k+ chunks/workspace |

**Mitigations on SurrealDB 3.3.5:**
- **Over-fetch + small-workspace fallback:** Fetch `top 40` from HNSW and `top 40` from BM25, filter strictly by company and permissions before RRF fusion, and for workspaces with `< 2,000` chunks (or when filtered HNSW returns `< k` hits) fall back to an exact in-workspace cosine scan over permitted chunks (same pattern as `similar.rs`).
- **Model/dimension swaps:** Store `(model, revision, dimension)` on every chunk row (same `ModelId` contract as `meaning_vector`). When the active embedding model changes dimension, drop and recreate the HNSW index at the new dimension while BM25 continues serving searches until the background re-index catches up.
- **Takeouts:** Add `document_chunk` to `door::KEPT_OUT` so vectors and derived text never bloat workspace backups; restore triggers a clean background re-index from the restored attachments and records.
- **Revisit trigger:** Only evaluate a dedicated vector store if measured workspaces exceed ~100,000 chunks or hosted SurrealDB RAM rises past the server budget.

### 3. Permission-aware retrieval (zero leakage)
Permissions are enforced server-side **before ranking and before any text reaches a model** (ADR 0011, ADR 0013):
1. **Workspace & company wall:** Queries run under the workspace's DB user (ADR 0023) with `company::wall` (`$auth.companies`) on `document_chunk.company`, matching `attachment` and `similar.rs`.
2. **Document & attachment rights:** Every chunk stores `read_permission` (copied from `attachment.read_permission` or the source module's read permission, e.g. `documents.read`) and is checked with `permission::allows_for(principal, ...)`. A person holding only `documents.own` (without `documents.read`) is restricted to documents explicitly handed to them in `document_reading` for the active revision.
3. **Principals & MCP:** Strangers, portal tokens, and table guests cannot call document Q&A. External MCP agents inherit the person's exact lending and permission set (spec 211).
4. **Special-category data (`src/platform/src/special.rs`):** Records tagged `special = "health" | "biometric" | "criminal"` are never sent to external models and remain closed on the hosted service while `special::is_open` is false.
5. **Live verification:** Before returning any chunk, the server verifies the source document/attachment still exists, is not removed/erased, and still matches the caller's live permissions — revoked access takes effect immediately with no stale cache.

### 4. Cited answers & source links
- **Action:** `documents.answer` (`ActionKind::Read`, audited in the hash-linked chain with shape and cited document IDs only — never raw query or answer prose, per ADR 0033).
- **Structured response (server-drawn surface, ADR 0015):** Returns an optional synthesised answer with `[1]`, `[2]` inline markers plus a `sources` array of server-verified passages: `{ index, documentId, number, title, revision, fileName, locator, snippet, state, link: { screen: "documents.document", about: { id } } }` and a receipt line ("Searched 142 documents · 4 passages matched").
- **Strict grounding:** The synthesis prompt instructs the model to answer only from the numbered passages and say "Not found in the documents you can read" when evidence is absent or below threshold. The server validates every citation index against `sources` and drops/flags unverified markers.

### 5. Re-indexing on change
- **Event-driven + idempotent sweep:** `After` hooks on `documents.register`, `documents.publish`, `documents.update`, `documents.recall`, attachment upload/delete, and opt-in record writes enqueue/update chunks immediately without failing the write on extraction or embedder errors. A low-priority background pass (batched at 32 chunks with 50 ms yield, mirroring `similar.rs`) reconciles missed writes, model swaps, and post-restore workspaces using `(attachment.checksum, text_hash, model, revision, dimension)`.
- **Visibility:** Each document shows its index state (`indexed`, `pending`, `unreadable` — e.g. scanned image PDF or oversize file) so users know when a file cannot be searched yet.
- **Erasure:** `src/platform/src/erasure/` deletes all `document_chunk` rows for erased attachments/records in the same sweep.

### 6. Limits, cost & AI credits
- **Hard caps:** `32 MiB` max file size; `250,000` chars / `200` chunks per file; per-workspace chunk cap (default `25,000` self-hosted, tiered on hosted); `top_k = 6` passages (~`3,000` input tokens max) per synthesis call; per-ask token and wall-clock ceilings from `agents::company::CompanyModel`.
- **Credit model fit:** Local embedding (`xlarge-meaning`), BM25 search, and extractive passage cards (no LLM call) cost **0 credits** (rate-limited, free like non-AI refreshes). LLM synthesis calls and cloud BYO embedding calls record `tokens_in` / `tokens_out` into `company_model_usage` and emit usage events to the planned workspace AI credit wallet / `AgentUsage` port (monthly allowance, 90% warning, hard stop at 0 credits). When a workspace hits 0 credits, `documents.answer` degrades gracefully to free extractive passage cards rather than failing completely.

### 7. Self-host story & embedding backends
1. **Default (local, offline, zero keys — ADR 0016):** `xlarge-meaning` (`granite-embedding-97m-multilingual-r2`, 384-dim, CPU, 1 GiB container cap) via in-process or `--meaning-url`. Works out of the box in Harbor.
2. **Optional local endpoint:** `Qwen3-Embedding-0.6B` (`XLARGE_MEANING_MODEL`) or an operator-configured local OpenAI-compatible `/v1/embeddings` endpoint (e.g. Ollama) via `egress::call_inside` (never typed on a screen).
3. **Optional BYO cloud embedding key:** Workspace-configured OpenAI-compatible `/v1/embeddings` endpoint with key sealed under `second_step::Key` (`KEPT_OUT`), routed through `egress.rs` (`https` only), closed on hosted until privacy/DPA pages cover it (same gate as `agents.rs`).
4. **No embedder configured:** Falls back cleanly to SurrealDB `FULLTEXT ANALYZER xlarge_search BM25` chunk search.

### 8. Languages
- Supports all shipped languages (`en`, `tr`, `de` in `src/platform/languages.toml`) and future registry additions.
- `granite-embedding-97m-multilingual-r2` handles cross-lingual retrieval (e.g. a Turkish question retrieving an English supplier contract); `xlarge_search` (`lowercase, ascii, edgengram(1, 64)`) handles Turkish morphology and ASCII-typed Turkish queries without touching SurrealDB's non-functional `snowball(turkish)` (ADR 0017). Turkish case folding reuses `help::search::lowered("tr", ...)`.
- The answer is written in the caller's negotiated language (`i18n::negotiate_signed_in`), while quoted snippets keep the source document's original language.

### 9. PII masking & prompt-injection defence (kept as today)
- **`blind` (default, including the company model):** No document text ever leaves the server to an external LLM. `documents.answer` returns **server-drawn cited passage cards** (ranked snippets, highlights, links) directly to the person.
- **`masked` (and local models):** Before synthesis, retrieved passages pass through `agents::redact` (workspace display names -> `@n`, PII patterns — e-mail, phone, IBAN, tax/national ID, plate, card, URL, long numbers -> `@p`), are wrapped in `agents::untrusted::marked()` fences, and are inspected by the outbound leak guard (`agents::guard`). On return, the server restores only `@n`/`@p` tokens that appeared in the caller's permitted passages.
- **`full`:** Owner opt-in (self-hosted or post-DPA); still wrapped in `agents::untrusted::marked()`, secrets and closed special-category fields remain excluded, and neither prompts nor replies are ever logged (`agents::NEVER_LOGGED`).
- **BYO cloud embeddings:** Refused at `blind`; at `masked`, chunks are passed through `agents::redact` before leaving the server.

## Questions for the owner

1. **Default behaviour at `blind` exposure:** At `blind` (the default for every workspace and the company model), should `documents.answer` return server-drawn cited passage cards (zero document prose sent to any cloud model), or should an owner opt into `masked` synthesis per workspace?
   - **Suggested answer:** Both — serve zero-leak extractive passage cards by default at `blind` (0 credits, immediate value for every workspace), and enable LLM-synthesised answers whenever the workspace runs a local model or explicitly switches to `masked`/`full`.
2. **Scanned PDFs (no text layer):** Many Turkish SMEs upload scanned contracts and stamped invoices as image-only PDFs. Should Phase 1 ship text-layer extraction only (marking image-only PDFs `unreadable` with a clear badge) and defer local OCR to a follow-up spec, or require OCR in Phase 1?
   - **Suggested answer:** Ship text-layer extraction first (pure Rust, bounded RAM/CPU, no native Tesseract/vision dependency) with a visible `unreadable (no text layer)` status badge, and add optional local OCR in a separate spec once retrieval quality and storage bounds are proven.
3. **Phase 1 record scope beyond `documents`:** Should Phase 1 index only `documents` (controlled documents + contracts) or also include `helpdesk` KB articles and `qms` procedures in the first slice?
   - **Suggested answer:** Index `documents` (active documents + contracts) first to prove the chunk pipeline, permission checks, and citation UI end-to-end, then turn on `[[answerable]]` for `helpdesk` and `qms` in Phase 2 using the same table.
4. **BYO cloud embedding keys on hosted:** Should cloud embedding keys follow the exact same `cloud_closed` legal/DPA gate as chat models (`agents.rs`), or remain self-host-only permanently since hosted already runs the shared `xlarge-meaning` service?
   - **Suggested answer:** Keep hosted on the shared `xlarge-meaning` service (zero extra per-workspace embedding keys or egress), and offer BYO cloud embedding endpoints for self-hosted workspaces behind the same `second_step::Key` + `egress.rs` rules.
5. **Workspace chunk ceiling on hosted plans:** What default chunk limit per workspace fits hosted storage and SurrealDB RAM budgets?
   - **Suggested answer:** `25,000` chunks (~125–250 typical business documents) included on standard hosted plans, configurable via server setting for self-hosters and higher hosted tiers.

## Acceptance criteria

- [ ] Active `document` files (`.pdf`, `.docx`, `.xlsx`, `.odt`, `.ods`, `.md`, `.txt`, `.csv`) are extracted with page/sheet/section locators, chunked within 512 tokens, and indexed into `document_chunk` (HNSW + BM25) inside the workspace's SurrealDB 3.3.5 database.
- [ ] A person without `documents.read` (or restricted by `company::wall`, `attachment.read_permission`, or `documents.own`) never receives a passage, citation, or synthesised claim from an unreadable file; revoking permission blocks retrieval on the very next call.
- [ ] Publishing a new document revision replaces the prior revision's active chunks, recalling a document excludes it from default Q&A, and deleting/erasing an attachment removes all its chunks.
- [ ] Every synthesised answer carries validated `[n]` citations mapped to server-verified source locators and clickable screen links, and refuses cleanly when no permitted passage answers the question.
- [ ] At `blind`, zero document prose is sent to an external model (extractive passage cards only); at `masked`, passages pass through `agents::redact`, `agents::untrusted::marked()`, and `agents::guard` before leaving the host.
- [ ] Synthesis calls meter tokens into `company_model_usage` / credit quota and fall back to free extractive passage cards when credits are exhausted; self-hosted servers work offline with `xlarge-meaning` or BM25-only fallback.
