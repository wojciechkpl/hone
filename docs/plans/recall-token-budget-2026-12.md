# Recall token budget (`[memory] max_tokens`)

Status: plan, 2026-12-07. Branch `fix/recall-token-budget`. Merge only after the
campaign-1 tag (`bench-prereg-c1`), so the Hone being measured does not change.

## Problem

Each turn, recall adds up to `top_k` (default 5) memories to the system prompt, whole, with
no size limit. Trigger-written `conversation` memories are full question-and-answer
transcripts. In one real store (1,047 of them) the median is about 2,000 tokens, the top
10% are over 8,500 and the largest is about 15,000. Five of them took about 24,000 tokens
of a 32,768-token local model window, and Ollama refused the prompt with a 400 error. The
only workarounds today are `exclude_kinds` and `top_k`; neither limits size.

## Change

A new key, `[memory] max_tokens`, mirroring `[retrieval] max_tokens` and
`[context.skeleton] max_tokens`:

| | |
|---|---|
| Default | `2000` |
| Range | 100–32,000; outside it is a config error naming the file and key (exit 2) |
| Project file | can only lower it; a higher value is ignored with a warning |
| Counted | the whole recall block as sent (heading, labels, line breaks), with `estimate_text_tokens` |
| Applies to | every recaller (`bm25`, `fts5`, semantic fusion, registered ones): the cut happens in the agent after recall |

Rule for a memory that does not fit is decision D1 below.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
    R[Recaller returns up to top_k memories, best first] --> N{Next memory fits whole<br/>in what is left of max_tokens?}
    N -- yes --> K[Add it whole] --> N
    N -- no --> D{D1}
    D -- A: cut --> C[Cut it to the space left, mark it cut, stop]
    D -- B: whole only --> S[Leave it out, try the next one]
    S --> N
    K -. none left .-> P[Block goes into the prompt;<br/>receipt lists kept ids, dropped ids, max_tokens]
    C --> P
```

## Where it touches

- `hone-config`: `MemoryTable.max_tokens`, validation, `StrategySelection.memory_max_tokens`
  (`Chosen<u32>`), trusted and project layers.
- `hone-core`: `ResolvedStrategies` carries it; `fetch_relevant_memories` applies it; kept
  ids feed the prompt, the `MemoryRecalled` event and the receipt; budget-dropped ids go into
  `RecallInfo.dropped`; the model-written warning only counts memories actually sent.
- Receipts: the built-in recall params gain `"max_tokens"`, so the recall strategy's
  `params_sha256` changes (golden values in four test files get new expected values).
- `hone strategies`: shows `max_tokens` with its origin under `memory.recaller`.
- `hone-eval` runner: passes it through like `top_k`.
- Docs: the `[memory]` table in `docs/configuration.md`; the "Keep recalled memories small"
  section of `docs/tutorials/local-model-remote-gpu.md`; a README "What's new" line.

## How it is built

Test-first, three separate agents: `test-architect` writes failing tests (config, agent
cut, receipts, `hone strategies`), `rust-expert` makes them pass without touching the
tests, `code-reviewer` reviews. Then `cargo test --workspace`, `cargo clippy`,
`cargo fmt --check`, and one live check against the local Ollama model if the box is on.

## Not in this change

- A default tied to the model's context window (for example 10% of it). The fixed default
  covers the reported case; a window-based cap can follow if needed.
- Hone's estimate counts Qwen's tokenizer about a quarter low; the budget uses the same
  estimate as the rest of the context code.
- No environment variable or flag for the key (retrieval has none either).

## Decision

- **D1 (user, 2026-12-07): cut, then stop.** Keep memories whole while they fit; cut the
  first one that does not fit to the space left (when at least 100 tokens remain), mark it
  cut, and stop. Whole memories only (as retrieval does) was the other option; with a store
  like the one above it would hide most conversation memories at the 2,000 default.

## Contract

Tests are written from these points, by a different agent from the one that implements them.

**Config (`hone-config`)**

- **C1** `[memory] max_tokens = N` parses into `MemoryTable.max_tokens: Option<u32>`.
- **C2** `pub const MEMORY_MAX_TOKENS_RANGE: RangeInclusive<u32> = 200..=32000` and
  `pub const DEFAULT_MEMORY_MAX_TOKENS: u32 = 2000`. The floor is 200, not 100, so the best
  memory always gets at least 100 tokens after the heading (K5).
- **C3** A value outside the range, in a user or a project file, is a config error naming
  that file: `memory.max_tokens = {t} must be between 200 and 32000`.
- **C4** `StrategySelection.memory_max_tokens: Chosen<u32>`, default 2000 with origin
  `default`. A user file (and `with_trusted_layer`) sets any in-range value. A project file
  value lower than the current one is applied; a higher one is ignored with the warning
  `memory.max_tokens = {t} is higher than the current limit; ignored (a project file can only lower it)`.

**Agent and receipts (`hone-core`)**

- **K1** The built-in recall strategy's params are `{"exclude": [...], "limit": k,
  "max_tokens": m}`, in its `StrategyId` and in the context receipt (the semantic fusion
  adds `rrf_k` and `semantic_fetch` as today). An agent built without `with_strategies`
  uses 2000.
- **K2** The block format is unchanged: `"\n\n## Relevant context from memory:\n"`, then
  `"- {label}{content}\n"` per memory. `estimate_text_tokens(block) <= max_tokens` always.
- **K3** Memories go in rank order; each is added whole while the whole block still fits.
- **K4** The first memory that does not fit whole: when `max_tokens - estimate_text_tokens(block
  so far) >= 100`, it is added cut. Its content becomes the longest prefix (on a char
  boundary) for which the block fits, followed by the marker
  `" [… cut to fit memory.max_tokens]"` (U+2026). The block then uses the space:
  `estimate_text_tokens(block) >= max_tokens - 16`. With less than 100 left it is not added.
  Either way, every later memory is left out.
- **K5** With non-empty content, the best-ranked memory always appears, whole or cut.
- **K6** The receipt's recall block sources and `MemoryRecalled` list only the memories
  sent (the cut one included), in prompt order. Memories left out appear in the receipt's
  top-level `dropped` as `SourceRef::Memory`, next to today's cut candidates.
- **K7** The "recalled model-written memory" untrusted label is set only when a memory that
  was sent is model-written.
- **K8** The budget also applies to a registered (custom) recaller's results.
- **K9** `hone strategies` (text and `--json`) shows `max_tokens` among the
  `memory.recaller` params, with its origin.
- **K10** The `hone-eval` runner's recaller id params include `max_tokens`.
- **K11** Existing golden values of the recall `params_sha256` (four test files) move to the
  new params; nothing else in those tests changes.
