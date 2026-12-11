# Context receipts: spec

Branch `feat/context-receipts`, stacked on `fix/context-phase-events` (PR A). Plan: `docs/plans/pluggable-context-implementation.md`, PRs B and C. Design: `docs/research/pluggable-context-memory-2026-11.md` §4.3.

## Problem

Nothing records what Hone put in front of the model. `MemoryRecalled` carries friendly keys and 80-character snippets, `ContextInjected` (sent since PR A) carries paths and scores for turn 1 only, and history compaction leaves no trace. So a user can't see which memories, files or summaries a call used, and `hone eval` (Phase 3) has nothing to score retrieval against. The Belief Ledger design (`traceable-memory-pivot-2026-08.md` §5.1) also needs each write's `read_set`, which is the recall part of a receipt.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  REC["recall"] --> B["blocks + sources"]
  SK["skills"] --> B
  INJ["injection (turn 1)"] --> B
  HIST["history + compaction log"] --> B
  B --> R["ContextReceipt<br/>(per model call)"]
  REQ["request: messages + tools"] -->|"sha256"| R
  R --> EV["AgentEvent::ContextAssembled"]
  EV --> J["--json: context[]"]
  EV --> SSE["SSE: context_assembled"]
  EV --> DB["PR C: session store,<br/>hone context show, audit, provenance"]
```

## Types (`hone-proto`, new module `receipt`)

As in the research doc §4.3, with these choices:
- `Slot`: `SystemPrompt`, `Recall`, `Skills`, `Injection`, `History`, `Retrieval` (reserved). snake_case on the wire.
- `SourceRef` (tagged `kind`, snake_case): `Memory { id, version: Option<u64> }`, `File { path, sha256: Option<String>, lines: Option<(u32,u32)> }`, `Message { index, sha256 }`, `ToolResult { call_id, sha256 }`, `Skill { name }`, `Command { argv, sha256 }`, `Chunk { index, chunk_id, sha256 }`, `Opaque { plugin, note }`.
- `StrategyId { slot, name, version, params_sha256 }`. Until PR D adds config tables, `params_sha256` is the SHA-256 of the strategy's parameters as canonical JSON (sorted keys), for example `{"exclude":["outcome"],"limit":5}` for recall.
- `ContextReceipt { turn, call, model, request_sha256, blocks, dropped, compaction, tools_offered }`, `BlockReceipt { slot, strategy, tokens, sources: Vec<ScoredSource>, duration_ms }`, `ScoredSource { source, score: Option<f32> }`, `CompactionStep { strategy, replaced: Vec<SourceRef>, derived: Option<SourceRef> }`.
- All types are `Serialize + Deserialize + Clone + Debug + PartialEq`, and round-trip through JSON.

## Rows (PR B)

| Row | Behaviour |
|---|---|
| CR1 | **One receipt per model call.** Every completion request the agent builds (each iteration of the tool loop, including the context-emergency call) is preceded by exactly one `AgentEvent::ContextAssembled { receipt }`. Provider-level retries and fallbacks of one request are not separate calls. `turn` is the agent's 1-based turn count; `call` is 1-based within the turn. |
| CR2 | **`request_sha256` identifies the request.** It is the SHA-256 (hex) of the canonical JSON of the request's messages and offered tool names, in the order sent. Two calls with identical messages and tools have equal hashes; any change to a message or the tool list changes it. `tools_offered` lists the tool names in order (empty under context emergency). `model` is the request's model id. |
| CR3 | **Blocks match what was sent.** One `BlockReceipt` per non-empty slot, in prompt order: `SystemPrompt` (no sources), `Recall`, `Skills`, `Injection`, `History`. `tokens` uses the agent's token estimator on that block's text. Since P0-A (`docs/plans/harness-p0-2026-12.md`), the `SystemPrompt` block's params are `{"text_sha256": <SHA-256 of the request's first message text>}`, or `{"text_sha256": null}` when the first message is not a system message. The hash covers the base prompt only: recall, skills and gathered sources are separate system messages. It is a content identity placed in params, so a consumer grouping blocks by `StrategyId` sees one system-prompt strategy per distinct prompt; this is chosen over a `Message` source to keep "`SystemPrompt` (no sources)". An empty prompt hashes `""`, even where an adapter then sends no system block at all (the Anthropic adapter, `claude-cli`). Building a receipt never changes the request: with the same inputs, the messages sent are byte-identical to the previous release. |
| CR4 | **Recall sources are memory ids.** The `Recall` block lists `Memory { id }` for each recalled memory, in prompt order, with strategy name `bm25` (or `bm25+semantic:rrf` when an embedder ran). Its params include the limit and excluded kinds. Candidates the strategy fetched but cut (semantic candidates beyond the limit, fused ids beyond 5) go in `dropped`. |
| CR5 | **Injection sources are files.** On turn 1 with injection on, the `Injection` block's strategy is `skeleton:<strategy>` (the `as_str` spelling from PR A), its sources are `File { path }` for each tier-2 hit with its score, and it appears on every call of turn 1 (the block lives in the first user message). Later turns have no `Injection` block. The injected text is part of the first user message, which `History` also lists, so block token counts can overlap and needn't sum to the request total. |
| CR6 | **Skills sources are skill names.** The `Skills` block lists `Skill { name }` for each matched skill. |
| CR7 | **History sources are message hashes.** The `History` block lists `Message { index, sha256 }` for every non-system message sent, where `index` is its position in the request and `sha256` hashes its role, text, tool calls and tool-call id. Implementation note (not tested): cache per-message hashes in the context manager rather than rehashing the whole history on every call. |
| CR8 | **Compaction is recorded.** Each receipt's `compaction` lists what the context manager changed since the previous receipt: phase compaction (PR A), graduated compression, tool-result dedup, and drop-oldest trimming. Each step names its strategy (`phase`, `graduated`, `dedup`, `drop_oldest`), the `Message` refs it replaced (with the hashes they had), and the derived message (`Message` ref of the summary or marker), or `None` when content was only removed. |
| CR9 | **Receipts reach `--json` and SSE.** The one-shot `--json` report gains `context: [ContextReceipt…]` in call order. The server's SSE and execution event-name maps send `context_assembled`. The TUI ignores the event (no change on screen). Worker agents in an orchestrated run send receipts on their own event channels; what the orchestrator forwards is unchanged. |
| CR10 | **No text in receipts.** Receipts contain ids, paths, hashes, names, scores and counts, never message, memory or file text. A test serialises a receipt from a turn whose memories, skills and messages contain a marker string and checks the marker isn't in the JSON. |

### Review round 1 (CR15–CR19)

Review measured receipt size: listing every history message on every call makes a session's receipts grow quadratically (300 messages ≈ 40 KB per receipt; a 150-call one-shot run ≈ 3.2 MB in `--json`).

| Row | Behaviour |
|---|---|
| CR15 | **History is listed incrementally.** The `History` block's sources list only the non-system messages that are new or changed since the agent's previous receipt (by hash), each as `Message { index, sha256 }` with its position in this request. The first receipt of an agent lists all of them. `ContextReceipt` gains `history_len` (the number of non-system messages sent) and `history_root` (SHA-256 hex of the newline-joined per-message hashes, in request order). A receipt's size no longer grows with the history: a session whose history grows to 300 messages emits receipts whose History sources stay proportional to the messages added per call. Unchanged messages that moved (middle-zone reordering) aren't relisted; `history_root` still commits to the full order. |
| CR16 | **Per-message hashes are cached.** The context manager keeps each stored message's hash and invalidates it when it rewrites, drops or replaces the message, so the History refs hash only new or changed messages. `request_sha256` still serialises the whole request once per call (deriving it from the cached hashes would change CR2's definition), so the per-call hashing cost is roughly halved, not made incremental. Not pinned by a test beyond CR15's results; review checked 4,733 cached hashes against fresh ones across every rewrite path with none stale. |
| CR17 | **The compaction log is consistent.** `flush_dropped_summary` logs the marker it replaces as `replaced` in a `drop_oldest` step. Within one drop pass, every `replaced` ref's index is its position before the pass started, so two refs never share an index. A dedup step's `replaced` ref is the incoming message's hash (it was never stored); the module docs say so, and say that compaction refs use stored-history positions while `History` refs use request positions, linked by `sha256`. |
| CR18 | **Recall naming follows the configuration.** The recall strategy is `bm25+semantic:rrf` whenever an embedder is configured and ran for the query, even if it returned nothing; otherwise `bm25`. The recall params come from the agent's constants (`SEMANTIC_RECALL_FETCH`, the RRF k, the limit), not literals in `receipts.rs`. |
| CR19 | **Injection tokens count the text sent.** The `Injection` block's `tokens` is estimated on the redacted block that goes into the prompt. |

Doc notes for PR C's user docs: receipts are local diagnostics. Message hashes are unsalted, so short common messages can be confirmed by guessing; file paths are as indexed (possibly absolute); imported memories may have descriptive ids. Don't publish receipts from private work. `request_sha256` covers the messages and tool names, not tool schemas or sampling parameters.

## Rows (PR C)

| Row | Behaviour |
|---|---|
| CR11 | **The agent keeps its receipts, and the CLI stores them with the session.**<br>• `AgentHandle::get_context_receipts().await -> Vec<ContextReceipt>` returns the receipts of this agent's life in order, like `get_messages`. The agent keeps at most the newest 10,000.<br>• The CLI session store gains a `context_receipts` table: session id, `run`, `seq`, `turn`, `call`, receipt JSON. A run is one process saving to that session: the first save of a process takes `run = max(run) + 1` for the session, and later saves in the same process append only receipts not yet stored (`seq` increasing). Turn numbers restart on resume, so `run` keeps them apart.<br>• Deleting a session deletes its receipts. Old databases gain the table in place. |
| CR12 | **`hone context show [--session NAME] [--run R] [--turn N] [--json]`.**<br>• Prints, per call: run/turn/call, model, the first 12 hex digits of the request hash, each block (slot, strategy, tokens, sources with scores), dropped sources, and compaction steps.<br>• Defaults: the most recently updated session; all runs; `--turn` without `--run` means the latest run.<br>• `--json` prints the stored receipts as a JSON array, each with its `run` and `seq`.<br>• An unknown session, run or turn exits with code 1 and a message on stderr. A session with no receipts prints a one-line note and exits 0. |
| CR13 | **Audit log.** With `--audit`/`HONE_AUDIT_LOG=1`, each receipt adds one `.hone/audit.jsonl` line: `span_kind: "context"`, `tool: "context_assembled"`, `arguments`: the receipt, `result_preview: ""`, `blocked: false`, `duration_ms`: the sum of the blocks' durations, the turn's `trace_id`, and the turn span as `parent_span_id`. `EgressEntry` gains no fields. |
| CR14 | **`honed` provenance.** `ProvenanceEvent::ContextAssembled { receipt_sha256, strategies, sources }` is appended to a run's chain for each `ContextAssembled` event: `receipt_sha256` is `sha256_hex` of the receipt's compact key-sorted JSON, `strategies` the block strategy names in order, `sources` every block's source refs in order. Existing chains (without the variant) still parse and verify, and a chain with it verifies. |

## Testing notes

- **CR1–CR8, CR10** through a real `Agent` with a scripted mock provider that records the requests it receives. Compare `request_sha256` with a hash computed from the recorded request. Use an `InMemoryStore` with seeded memories, a skill registry with one trigger, and a context config small enough to force compression and trimming.
- **CR3 byte-identity:** record requests for a fixed scripted session and compare with a golden JSON fixture captured from the base branch (generate the fixture before implementing).
- **CR9** in `bins/hone` (the `--json` builder) and `hone-server` (event-name maps).
- **CR11–CR14** in their crates. CR11 and CR12 run the `hone` binary against a temp `HOME` with a scripted provider where one exists, or exercise the store and the `context show` renderer directly.

## Out of scope

- Strategy selection by config (PR D); until then `params_sha256` hashes built-in parameters.
- Showing receipts in the TUI or desktop app.
- `hone memory blame`.

## Review round 1 for PR C (CR20–CR24)

| Row | Behaviour |
|---|---|
| CR20 | **`hone trace` doesn't count receipts as tools.** `hone trace stats` and `hone trace list` skip audit lines with `span_kind: "context"` in tool counts and tool tables, and show them as a separate "model calls" count per session and in total. |
| CR21 | **Receipts are stored by ordinal, not position.** Each agent numbers its receipts 1, 2, 3, … for its whole life and has an id. `AgentHandle::context_receipts_after(ordinal) -> ReceiptBatch { agent_id, items: Vec<(u64, ContextReceipt)> }` returns the kept receipts with ordinals above `ordinal`. `SessionStore::append_context_receipts` takes a `ReceiptBatch`; a run is one (process, session, agent id), so a new agent saving under the same session starts a new run, and `seq` is the ordinal. When the agent has dropped receipts that were never stored (the 10,000 cap), the first stored `seq` jumps and a warning is logged; later receipts are still stored. `get_context_receipts()` stays. |
| CR22 | **Concurrent first saves don't collide.** The new run number is computed and the rows inserted in one `BEGIN IMMEDIATE` transaction, so two processes first-saving the same session get runs N and N+1, and neither loses its receipts. |
| CR23 | **`hone context show` only reads.** It opens the sessions database read-only, doesn't create tables (a database without the receipts table shows the "no context receipts" note), and resolves the session by id without loading its messages. |
| CR24 | **User docs.** A "Context receipts" section in `docs/configuration.md` (or its own page linked from the README) says what receipts record, where they're stored (`sessions.db`, `.hone/audit.jsonl` with `--audit`, `honed` provenance), how runs and turns are numbered (a new run per process; `hone --session NAME` replaces the session's messages, so older runs' message refs may no longer match), and the privacy notes: receipts hold ids, paths and hashes, never text; hashes are unsalted, so short messages can be confirmed by guessing; paths are as indexed; don't share audit logs from private work. Docs only. |

## Review round 2 for PR C (CR25–CR27)

| Row | Behaviour |
|---|---|
| CR25 | **`hone context show` never prints raw control characters.** Every string taken from a receipt (file paths, command argv, skill names, memory ids, opaque notes, the model name, strategy names) is shown with control characters escaped (`\u{1b}` style), so a repository file name or a model-chosen argument can't move the cursor, retitle the terminal or forge lines. `--json` is unchanged (serde already escapes). |
| CR26 | **The text output shows the whole history, not only what's listed.** Each receipt's history line reads like `history: 5 messages (2 new listed), root e09db7e7317a` (the first 12 hex digits of `history_root`), followed by the listed refs. The docs' "Reading history refs" paragraph says what the root is (the SHA-256 of the newline-joined hashes of the request's non-system messages, in order), that `--json` gives it in full, and that it's for tools holding the transcript to verify against; it drops the instruction to check it by hand. |
| CR27 | **Small cleanups.** `ReceiptBatch` is declared above the `#[allow(deprecated)]` re-export in `hone-core/src/lib.rs` so builds don't warn; `append_context_receipts` uses sqlx's `begin_with("BEGIN IMMEDIATE")` so a dropped future or failed rollback can't return a connection mid-transaction; the docs say a run is one (process, session, agent). |
