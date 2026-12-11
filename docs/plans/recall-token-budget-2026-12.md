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
| Range | 200–32,000; outside it is a config error naming the file and key (exit 2) |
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

## Round 2 (after review, 2026-12-07)

The review approved round 1 with no blocking defect. These points close its findings.

**Contract additions**

- **K12** The budget counts the recall message exactly as sent (`"# Relevant Memories\n\n"`
  plus the block), so the context receipt's recall `tokens` never exceed `max_tokens`. The
  K4 "space left" is measured on that message too. The lower bound stays: receipt tokens
  `>= max_tokens - 16` when a memory was cut.
- **K13** When no memory is sent, the memories left out are still listed in the receipt's
  `dropped`. This can only happen with a programmatic `StrategySelection` below the config
  floor; retrieval already does the same.
- **K14** A cut model-written memory keeps its label: its line is exactly
  `"- (model-written) {prefix} [… cut to fit memory.max_tokens]\n"`.
- **T1** The 100-token threshold is pinned: exactly 100 tokens left cuts, 99 left leaves out.

**Code (no behaviour change beyond K12–K13)**

- The cut search no longer re-encodes the whole block on every step. Measured on a scratch
  copy of the round-1 loop: five 60,000-character memories took 20 ms at `max_tokens = 2000`
  and 217 ms at 32,000 for normal text, but 1.1 s and 15–34 s for long runs without spaces
  (cl100k is quadratic within one unsplit run).
- The cap moves into a pure function that can be unit-tested. `derived()` uses
  `DEFAULT_MEMORY_MAX_TOKENS`. A compile-time or unit check ties `MIN_CUT_TOKENS`, the
  heading cost and the 200 floor together (K5). Doc comments on `RecallInfo.dropped` and
  `fetch_relevant_memories` name the cap.
- New clippy warnings on changed lines go (four `manual_range_contains` in tests, one
  `collapsible_if` in config); the new test files are run through rustfmt; the `filler()`
  fixture helper stops re-encoding after every word.

**Docs:** a registered recaller's receipt keeps its own strategy id, so the cap shows there
only through `tokens` and `dropped`; `hone strategies` and `hone-eval` ids show the value.

## Round 3: faster cut search (2026-12-08)

Asked for after the draft PR: the follow-up the second review measured ("fix (b)").
`longest_prefix_that_fits` stops bisecting over prefixes, which re-encodes up to ~48 KB
about 15 times for a long run without spaces.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
    W[Encode the window of content once<br/>grow it until it holds more than fits] --> T[Walk token byte lengths to<br/>left minus cost of head + marker]
    T --> B[Snap to a char boundary]
    B --> V{Line fits?}
    V -- yes --> D[Use that prefix]
    V -- no --> S[Step back one token] --> B
```

- A `pub(crate)` helper in `context.rs` gives the byte end of each token of one encode
  (the tokenizer is private there).
- **K4 wording:** "the longest prefix that fits" becomes "a prefix that fits, ending on a
  token of the content's own encoding": it can be a few tokens shorter than the longest,
  at most the tokens of the char it stops before plus one for the join. Every tested K4
  bound stays: message tokens in `max - 16 ..= max` when cut, a
  prefix of the content on a char boundary, the marker, the 100/99 threshold.
- **Order:** guard tests first (`test-architect`): cuts of long runs without spaces
  (letters, `=`, CJK, emoji with joiners), passing on the current code. Then the change
  (`rust-expert`, tests untouched), then review with re-timing (`code-reviewer`).
- **Expected**, from the review's prototype (five 60,000-character memories, release):
  letters at 32,000 from 8.1 to 4.6 s, normal text at 2,000 from 10 to 3 ms, encodes per
  cut from about 17 to 6–9.

**Result (review 3: APPROVE, 2026-12-08).** Same five memories, release, before → after:
normal text 12 → 3 ms at 2,000 and 25 → 21 ms at 32,000; letters without spaces 279 →
114 ms and 7.9 → 4.5 s; CJK 88 → 62 ms and 2.0 → 1.8 s; `====` unchanged (3.1 s and
7.2 s: those memories fit whole and must be counted). Fuzz of 7,000+ cuts and full fits:
none over the limit, off a char boundary or under `max - 16`; shortfall against the
longest prefix 0.84 tokens on average, at most 4 (5 before a char of several tokens),
at most 96 characters (in runs where one token covers dozens of `=`).
