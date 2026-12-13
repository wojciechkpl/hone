# Harness P0: three fixes before the decomposition

Written 2026-12-11. P0 of `docs/research/harness-decomposition-2026-12.md` §5. It covers three things:
- the bugs found in that review;
- the tool-result overflow seen in campaign-1 smoke on 2026-12-11;
- token counting for models whose tokenizer is not `cl100k`.

P0 adds no new architecture. Its three PRs each use the TDD loop: test-architect, implementer, reviewer.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  M[origin/main] --> A["P0-A receipts<br/>writer slot + system-prompt params"]
  M --> B["P0-B token calibration<br/>learn ratio from reported prompt tokens"]
  B --> C["P0-C tool-result cap<br/>(stacked on B: uses the ratio)"]
```

**Where the work happens:**
- One worktree, `.claude/worktrees/harness-p0`, with one branch per PR.
- One `target/`, because the disk is nearly full.
- Tests run with `HONE_CONTEXT_WINDOW` and `OLLAMA_HOST` unset.

**Campaign 1 is unaffected:** it measures Hone at the pinned `e7c66a6`.

## P0-A: receipts name things correctly

Branch `fix/p0-receipts`.

- **A1 Writer ids use their own slot.**
  - The `tool` and `triggers+tool` writers (`crates/hone-core/src/strategy.rs`, `with_builtins`) build their `StrategyId` with `Slot::MemoryWriter`, not `Slot::Recall`.
  - This is spec row S21 in `docs/plans/strategy-registry-spec.md`.
  - All four writers (`triggers`, `tool`, `triggers+tool`, `off`) report `Slot::MemoryWriter` through `ResolvedStrategies::writer_id()`.
  - No CLI, receipt or eval output changes today: `hone strategies` prints the writer's name, receipts carry no writer block, and `hone eval` builds its own ids.
- **A2 The system-prompt block identifies its text.**
  - In the context receipt, the `SystemPrompt` block's params are `{"text_sha256": "<lowercase hex SHA-256 of the system message's text>"}`, not `{}`.
  - Two requests with the same system prompt have the same `params_sha256`, and different prompts have different ones.
  - The block's name (`system_prompt`), slot, token count and position are unchanged.
  - When a request has no system message, the params are `{"text_sha256": null}`.
- **A3 Nothing else moves.** Golden values that change only because of A1 or A2 are updated in the same PR, and each changed golden value is named in the PR body.

## P0-B: token counts calibrated to the model

Branch `fix/p0-token-calibration`.

- **Problem.** Hone counts every token with `cl100k_base` (`context.rs`, `estimate_text_tokens`), but the served model's tokenizer differs.
  - Qwen, for example, splits digits one by one.
  - So a request that fits by Hone's count can exceed the server's window. vLLM then answers 400 ("maximum context length … at least 65537 input tokens").
  - `ModelProvider::estimate_tokens` exists but is never used for fitting.
- **Fix without a new dependency.** Every model response reports the prompt's real token count. Hone learns, per model, how much its estimate under-counts, and fits requests against a budget shrunk by that ratio.

- **B1 A ratio is learned per model.**
  - After each model call whose response reports prompt tokens, the agent compares them with its own `cl100k` estimate of the same request:
    - `reported = input + cache_read + cache_write`, from the response's `TokenUsage`;
    - `estimated` = Hone's estimate of the exact message list it sent, plus the tool schemas.
  - **One message estimator.** Hone's per-message estimate counts a message's text and its tool calls (name and serialized arguments). Both fitting and calibration use it, so the ratio is learned against the same quantity fitting measures. Before this, `as_text()` left out tool-call arguments, so a large `write_file` call was invisible to fitting and would have been learned as a lasting ratio.
  - The ratio for that model becomes `max(current, reported / estimated)`, clamped to `[1.0, 2.0]`. It starts at `1.0`.
  - It never goes down within a session: an overflow is a failed turn, and trimming a little too much is not.
- **B2 Some observations are skipped:**
  - when `estimated < 512` (too small to be a stable ratio);
  - when `reported` is 0 or missing;
  - when the provider runs its own tools (`runs_own_tools()`, for example the `claude` CLI).
- **B3 Fitting uses the ratio.**
  - Every check of a request's size against the context budget uses `estimated × ratio`:
    - per-request fitting (`build_messages_hashed_fitted_for` and its callers);
    - the 95% emergency check in the turn loop.

    (There is no context-size progress event; `BudgetProgress` is the orchestrator's cost event.)
  - Equivalently, it checks `estimated` against `budget / ratio`.
  - **Fallbacks.** The budget is already the smallest window across the model and its `fallback_models`. In the same way, the ratio used is the largest learned ratio across the model and its fallbacks, so a request fitted for the primary still fits when a fallback with a coarser tokenizer serves it.
  - **The wrap-up moves too.** The "context nearly full" wrap-up now comes at `0.95 / ratio` of the budget by Hone's count. The CHANGELOG says so.
  - Token numbers shown elsewhere (receipt block tokens, `hone context show`) stay `cl100k` estimates.
- **B4 The ratio is visible.**
  - `ContextReceipt` gains `token_ratio: f32` (serde default `1.0`, so older receipts still parse), holding the ratio used to fit that request.
  - A `tracing::info!` line logs each change of the ratio with the model id, old value and new value.
- **B5 It can be turned off.**
  - `[context] calibrate_tokens = true | false`, default `true`.
  - A project file can turn it off but not on when the user file turned it off, following the existing narrowing rule.
  - With `false`, the ratio stays `1.0` and today's behaviour is unchanged.
  - It is shown in `hone strategies` with its origin, and it is part of `hone eval`'s strategy ids.
  - Agents built without a resolved strategy selection (orchestrator lead and workers, the reviewer, server `/execute`) keep the default `true`, like the other strategy settings. The docs say so.
- **B6 A model switch keeps per-model ratios.** `/model` or a fallback to another model uses that model's own ratio, starting at `1.0`.
- **B7 One usage convention.** `TokenUsage.input` excludes cached prompt tokens in every adapter, as Anthropic's does and as `calculate_cost` assumes.
  - **The bug:** the OpenAI adapter put the full `prompt_tokens` in `input` and the cached part of it in `cache_read` too. Calibration counted cached tokens twice, which on a warm cache sent the ratio to the 2.0 clamp. Pricing charged them twice as well: once at the input rate and once at the cache-read rate.
  - **Now:** `input = prompt_tokens − cached_tokens` and `cache_read = cached_tokens`.
  - **Ollama:** it reports `prompt_eval_count` without KV-cache hits, so it under-reports. Calibration then sees ratios below 1.0 and ignores them, which is safe but means it rarely engages on Ollama. The CHANGELOG says so.
  - **Pricing must not under-count after the change.**
    - A price entry with no `cache_read_per_million` now charges cached tokens at the input rate. Before, they cost nothing. So a missing price over-counts and never under-counts.
    - The built-in `openai:gpt-4o` and `openai:gpt-4o-mini` entries get OpenAI's cached-input rates, $1.25 and $0.075 per million.
    - The cost tests use the shipped table (`default_table()`), not hand-built entries.
- **B8 Receipts count like fitting.** The receipt's block token counts use the same message estimator, so `hone context show` and fitting agree on a history with large tool calls. That estimator adds 4 tokens of framing per message, as fitting always did, so every block reads a few tokens higher than before.

## P0-C: cap a single tool result

Branch `fix/p0-tool-result-cap`, stacked on P0-B.

- **Problem.** One tool result goes into the context whole. On 2026-12-11 a single `read_file` returned 172,415 characters, and the request overflowed the server's 65,536-token window. Shell output is not capped at all (`hone-tools/src/shell/mod.rs`).
- **Fix.** The one place a tool result becomes a model message (`tool_result_message` in `agent.rs`) cuts any result larger than a share of the context budget. It keeps the head and the tail and says how to ask for less.

- **C1 The cap:**
  - `cap = floor(tool_result_max_share × request budget)`, in Hone's own (`cl100k`) tokens;
  - the request budget is the one fitting uses, which already divides by P0-B's ratio (the largest across the model and its fallbacks);
  - a result is cut when its Hone estimate is over `cap`. The ratio is applied once, through the budget.
  - The cap is computed when the result is added, from the ratio known then. A later rise in the ratio doesn't re-cut results already in the history; fitting handles that.
- **C2 The cut:**
  - **What is kept:** the first part of the result, up to about 70% of the cap, and the last part, up to about 30%. Room for the marker is reserved inside the cap, so a cut result never goes over it, unless the cap is smaller than the marker itself (about 70 tokens). Cuts fall on line boundaries when one exists within 200 bytes, and always on UTF-8 character boundaries.
  - **The marker** between the two parts:
    `[hone: cut about {N} tokens from the middle of this tool result; it was larger than {P}% of the context budget. Ask for less: read_file with an offset and limit, grep for what you need, or filter command output with grep, head or tail.]`
  - **JSON results are shrunk recursively, and stay valid JSON.** A result that parses as JSON (for example the shell's `{"stdout", "stderr", "exit_code"}`, `glob`'s `{"files": [...]}`, `grep`'s matches, or an MCP list) is shrunk to the room it has:
    - **Object:** fields small enough to keep whole are kept whole. The room left is split equally among the larger fields (each is bigger than an equal share), and each is shrunk to its share. So two large shell streams both keep their head and tail, and a slightly larger stderr never loses most of what it kept.
      When the object has so many fields that a share would be smaller than two markers, fields are dropped from the middle in sorted key order, like array elements. The first fields up to about 70% of the room and the last up to about 30% are kept. A boundary field too big for its side is shrunk rather than skipped. One marker field with key `"…"` stands for the dropped fields; `…` sorts after every ASCII key, so it usually appears last in the output.
    - **String:** cut as text, keeping head and tail around a marker.
    - **Array:** the first elements, up to about 70% of its room, and the last, up to about 30%, are kept, with one marker string element in between. An element too big for its share is itself shrunk, recursively, rather than dropped, so nested and grouped results keep something from each end.
      - When one side would take every remaining element (for example a one-element array, the shape of an MCP result's `content`), it gets the whole room.
      - The marker element appears only when elements were dropped, and its N counts only the dropped elements, because a shrunk element reports its own cut. So the markers' N values add up to what was really removed.
      - **Element sizes add up to the array's size.** Measured alone, a short string costs more tokens than it does inside the array (a `","` between two strings is one token), so summing elements measured alone over-counts a long list of short strings by 20–25% (`glob`'s paths, `grep`'s matches). The element sizes used to fill the head and tail are adjusted so that they add up exactly to the array's own measured size, less its brackets: the difference is spread in equal whole-token shares, with the remainder spread one token at a time, so the sum is exact (an element's size never goes below 1). Scaling in proportion was tried and under-counted the cheap early elements, so the head took more than its room. The marker's N is the size of the dropped elements measured together as one array, so it doesn't depend on the adjustment. Then N is within about 10% of what was really removed, also for long lists of single characters or short words, and for paths and matches the head and tail fill about 90% or more of the room.
      - **Nothing dropped, one element shrunk.** When every element is kept and the head had to shrink one of them (for example an MCP `content` of one large text block and a small footer block), the shrunk element gets all the room the other elements leave, not only the head's 70%.
      - **Each element is shrunk at most once per level.** The room an element gets is decided before it is shrunk: when the elements after it fit the tail whole, it gets all the room they leave, at once. Shrinking an element and then shrinking it again with more room doubles the work at every nesting level, so a 12-deep result would take minutes. A 12-deep single-element chain, or 8 levels of `[element, small footer]`, around a 20K-token string at a 16K cap is shrunk in under 5 seconds in a debug build.
    - **Numbers, booleans and null** are kept.
    - The result is valid JSON for caps from about 1,500 tokens, unless a single object key is itself larger than the cap (keys are never cut). This was measured, not proven: in a sweep of 12 shapes, caps from 1,500 to 20,000 never fell back. Below that, a shrunk element or field sometimes can't fit the marker plus some of its own content, and the result is then cut as plain text, still within the cap. Typical caps are far larger: a quarter of a 32K window's budget is about 7,000 tokens.
    - Each level measures its children once, so the cost of shrinking is about the result's size times its nesting depth. Tool results nest a few levels: an MCP result with a 100K-token text at 5 levels takes about 0.4 s in a release build. A faster bottom-up measurement is left for later.
    - **Known limits, not fixed in P0-C:**
      - Re-cutting an object that already has a `…` field (a session loaded with a smaller cap) keeps the older marker, so the second cut isn't counted in it.
      - An object with many medium fields, each larger than its equal share (for example 100 fields of 200 tokens at a 16K cap), gets a marker in every field, so markers can take close to half the output.
      - A string's N counts its raw text, not its escaped JSON, so for JSON text inside an MCP block N is about 80–90% of what was removed.
  - **Cut or not is decided by the cap, never by content.** A result whose text happens to contain the marker text, for example a file of Hone's own source or a saved session, is cut like any other, and it isn't counted as cut unless Hone cut it.
- **C3 Ordering:**
  - redaction runs before the cut, and the redaction note stays;
  - the cut applies to every tool result, whether built-in, MCP, `memory_write` or error, in both the parallel and the sequential dispatch path;
  - one tool message never goes over the cap. When a guard note or auto-read is appended to a call's own result, the auto-read gives up room first: it is cut to what the call's result and the guard's hint leave, so the read's header survives. The combined message is then capped as a final safety.
  - Tool messages loaded through `LoadHistory`, for example from sessions saved before this change, are capped as they are loaded, by the same JSON-aware rule. The next save stores the cut version, as compression and trimming already do; the CHANGELOG says so.
  - The guard auto-read is cut once, to the room left by the call's own result, so its one marker states the real amount, and the cut is counted.
  - The orchestrator's merge prompt is not a tool result and stays out of scope; the PR body says so.
- **C4 Configuration:**
  - `[context] tool_result_max_share`, default `0.25`, allowed range `0.05` to `0.9`;
  - a project file can only lower it;
  - it is shown in `hone strategies` with its origin, and it is part of `hone eval`'s strategy ids, like `calibrate_tokens`.
- **C5 It is visible.**
  - Each cut logs `tracing::info!` with the tool name and the tokens before and after.
  - `ContextReceipt` gains `tool_results_cut: u32` (serde default `0`): the number of tool messages in that request that Hone cut in this run. A result cut by an earlier run and loaded on resume isn't counted.
  - The count is tracked per stored message, so a provider that reuses tool-call ids (Ollama's `call_{name}`) doesn't make later uncut results count. A history dedup pointer to a cut result counts as cut.

## Not in P0

- A real per-model tokenizer, a `TokenCounter` trait, or a `ToolResultShaper` kind (P3).
- Saving cut output to a file. That needs a place the model may read, and `read_file` is confined to the workspace.
- PR #142 (`[memory] max_tokens`) is separate. If it merges first, P0-B and P0-C rebase onto it.
