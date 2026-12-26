# Configuration reference

<p align="center">
  <img alt="config files" src="https://img.shields.io/badge/config-TOML%20%2B%20Markdown%20%2B%20JSON-6e40c9">
  <img alt="env vars" src="https://img.shields.io/badge/env%20vars-40%2B-1f6feb">
  <img alt="permissions" src="https://img.shields.io/badge/permissions-allow%20%7C%20ask%20%7C%20deny-e8445a">
</p>

Hone has no single settings file. Each file below is read by one part of Hone, and most
behaviour is controlled by environment variables and CLI flags. This page lists every file
and variable that the code reads today, and says plainly where a setting is parsed but not
applied yet.

## At a glance

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  subgraph inputs["What you write"]
    ENV["Environment variables"]
    FLAGS["CLI flags"]
    CFG["config.toml"]
    PERM["permissions.toml"]
    MCPJ["mcp.json"]
    MD["HONE.md"]
    AG["agents/*.md<br/>commands/*.md"]
    TH["theme.toml"]
  end
  subgraph hone["What reads it"]
    DET["Provider detection"]
    RES["Config resolver<br/>(model, provider settings,<br/>session budget)"]
    GATE["Permission gate"]
    MGR["MCP manager"]
    SYS["System prompt"]
    REG["Agent registry,<br/>TUI slash commands"]
    TUI["TUI theme"]
  end
  ENV --> DET
  FLAGS --> DET
  CFG --> RES
  RES --> DET
  PERM --> GATE
  MCPJ --> MGR
  MD --> SYS
  AG --> REG
  TH --> TUI
```

## Files

| File | Read by | Format | Applied? |
|---|---|---|---|
| `~/.config/hone/config.toml`, `<cwd>/.hone/config.toml` | `hone`; `honed` reads the user file only | TOML | **yes**: model, routing by complexity, fallback models, provider settings, session budget. `[sandbox]`, `[server]` and `daily_limit_usd` are not applied, and Hone warns when they are set ([details](#configtoml)). `honed` takes only `default_model`, `[providers.*]` and `[pricing]` from the user file ([details](#honed-models)) |
| `~/.config/hone/permissions.toml`, `<cwd>/.hone/permissions.toml` | `hone`, `honed`, `hone-mcp-server` | TOML | **yes** ([Permissions](#permissions)) |
| `~/.config/hone/mcp.json`, `<cwd>/.hone/mcp.json` | `hone` | JSON (Claude Code compatible) | **yes**; the project file only in folders listed in `[mcp] trusted_projects` ([MCP servers](#mcp-servers)) |
| `~/.config/hone/HONE.md`, `<project root>/HONE.md`, `<cwd>/HONE.md` | `hone` | Markdown | **yes** ([HONE.md](#honemd)) |
| `~/.config/hone/agents/*.md`, `<project root>/.hone/agents/*.md` | `hone`, `honed` | Markdown + YAML front matter | **yes** ([Agents and commands](#custom-agents-and-slash-commands)) |
| `~/.config/hone/commands/*.md`, `<project root>/.hone/commands/*.md` | `hone` TUI | Markdown | **yes** |
| `~/.config/hone/theme.toml` | `hone` TUI | flat `key = "#rrggbb"` lines | **yes** ([Theme](#theme)) |

`<project root>` is the nearest ancestor of the working directory that contains `.git`,
`Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod` or `pom.xml`. `<cwd>` is the
working directory itself: those files are **not** looked up in parent directories.

---

## Choosing a provider and model

Hone first looks for an explicit model choice: `--model`, then `default_model` in
`config.toml` (the project file before the user file), then the model you picked in
`hone configure`. With none of these, it takes the first provider that is available:

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
  M{"--model, default_model<br/>or wizard model?"} -->|yes| M1["the provider its prefix names<br/>(exit 1 if its key is missing)"]
  M -->|no| A{"Anthropic key?"}
  A -->|set| A1["anthropic:claude-sonnet-4-5<br/>or [providers.anthropic].model"]
  A -->|unset| B{"OpenAI key?"}
  B -->|set| B1["openai:gpt-4o<br/>or HONE_OPENAI_MODEL / [providers.openai].model"]
  B -->|unset| C{"claude on PATH?"}
  C -->|yes| C1["claude-cli:claude-sonnet-4-5<br/>(no Hone tools)"]
  C -->|no| D{"gemini on PATH?"}
  D -->|yes| D1["gemini-cli:gemini-2.5-pro<br/>(no Hone tools)"]
  D -->|no| E{"Ollama answers and<br/>has its model?"}
  E -->|yes| E1["ollama:llama3.2<br/>or [providers.ollama].model"]
  E -->|no| X["Exit 1 with setup hints"]
```

A model id is `<provider>:<name>`. The accepted prefixes are `anthropic:`, `openai:`,
`ollama:`, `claude-cli:` and `gemini-cli:`. The name must not be empty, must not start
with `-`, and must not contain spaces or control characters. An explicit choice always
uses the provider its prefix names:

- `anthropic:` and `openai:` need their API key. Without it Hone exits 1 and says which
  variable to set; it doesn't fall back to another provider. Keyless OpenAI-compatible
  servers (a local vLLM, for example) still need a placeholder key such as
  `OPENAI_API_KEY=local`.
- `ollama:` connects to `[providers.ollama].base_url`, by default `http://localhost:11434`.
- `claude-cli:` and `gemini-cli:` run those CLIs, even when an API key is set.
  `claude-cli:` keeps one long-lived `claude` process per base prompt (the first system
  message) and sends each turn's memories, skills and other context with the turn. The
  first base prompt it sees is treated as the main conversation, and any process that has
  served two or more turns is protected the same way: neither is closed for idleness or
  evicted ahead of less-used ones. The main conversation, each orchestrator worker and each
  `@persona` turn have different base prompts, so a persona or worker turn uses its own
  `claude` process and doesn't see the main conversation's earlier turns (nor does the main
  conversation see theirs). At most four processes are kept; when a new base prompt needs
  one more, Hone closes the process with the fewest turns (least recently used first),
  never the first one. A process with fewer than two turns, other than the first, that has
  been unused for more than 5 minutes is closed the next time the provider is used, so
  finished workers don't keep `claude` processes alive.

**Where each setting comes from**, highest first:

| Setting | Sources |
|---|---|
| Model | `--model` → `default_model` (project, then user) → wizard model → auto-detection |
| Anthropic key | the variable named by `[providers.anthropic].api_key_env`, else `ANTHROPIC_API_KEY` → wizard key |
| OpenAI key | the variable named by `[providers.openai].api_key_env`, else `OPENAI_API_KEY` → wizard key |
| OpenAI base URL | `HONE_OPENAI_BASE_URL` → `[providers.openai].base_url` → wizard `base_url` |
| Anthropic base URL | `[providers.anthropic].base_url` → Anthropic's API |
| Ollama base URL | `[providers.ollama].base_url` → wizard `base_url` → `http://localhost:11434` |
| Model when detection picks OpenAI | `HONE_OPENAI_MODEL` → `[providers.openai].model` → wizard model → `gpt-4o` |
| Model when detection picks Anthropic / Ollama | `[providers.<p>].model` → wizard model → `claude-sonnet-4-5` / `llama3.2` |

An empty environment variable counts as unset. When `api_key_env` names a variable that
isn't set, Hone doesn't fall back to the default variable.

| Provider | How to enable | Hone's tools | Notes |
|---|---|---|---|
| Anthropic | `ANTHROPIC_API_KEY=sk-ant-...` | yes | Default model `claude-sonnet-4-5` |
| OpenAI | `OPENAI_API_KEY=...` | yes | Default model `gpt-4o` |
| OpenAI-compatible | `OPENAI_API_KEY` + `HONE_OPENAI_BASE_URL` (+ `HONE_OPENAI_MODEL`), or `[providers.openai]` | yes | DeepSeek `https://api.deepseek.com`, OpenRouter `https://openrouter.ai/api/v1`, vLLM `http://localhost:8000/v1`, ... The URL may end in `/v1` or not; Hone sends requests to `<base>/v1/chat/completions`, so the endpoint must serve that path (Azure, Zhipu `…/api/paas/v4`, Gemini `…/v1beta/openai` and Cloudflare's `…/openai` route don't) |
| Ollama | `ollama serve` + `ollama pull llama3.2` | yes | URL from `[providers.ollama].base_url`, default `http://localhost:11434` |
| Claude CLI | `claude` on `PATH` | no: runs its own tools | Permission mode `acceptEdits` unless `HONE_CLAUDE_PERMISSION_MODE` is set |
| Gemini CLI | `gemini` on `PATH` | no: runs its own tools | |

> [!NOTE]
> The Claude CLI and Gemini CLI adapters run their own tools, which Hone's permission
> rules can't see. With a non-empty permission policy, Hone refuses them unless you set
> `HONE_ALLOW_UNGATED_PROVIDER=1`. See [Permissions and sandbox](permissions-and-sandbox.md#providers-that-run-their-own-tools).
> For the same reason, a project `config.toml` can't choose them.

`hone eval` and `hone spec` use the resolved keys and endpoints, but not the model
choice: they take Anthropic if a key is available, else OpenAI, with their own model.

### What `hone configure` writes

The wizard asks for a provider (Anthropic, OpenAI, DeepSeek, OpenRouter, Ollama or
Claude CLI), an API key when one is needed, and a model, then sets the `[provider]`
table in `~/.config/hone/config.toml`:

```toml
[provider]
name = "deepseek"
api_key = "sk-..."
model = "deepseek-chat"
base_url = "https://api.deepseek.com"
```

It changes only `name`, `model`, `api_key` and `base_url` in that table, and removes
`api_key` or `base_url` when the new provider doesn't use one. Everything else in the
file stays, comments included: `[providers.*]`, `default_model`, `fallback_models`,
`[[routing]]`, `[pricing]`, `[mcp]`, `[server]` and so on.

- **A file it can't read.** If `config.toml` isn't valid TOML (or UTF-8), or it or its
  folder is read-only, the wizard stops before asking anything and leaves the file as it is. The
  message gives the line and column, never the file's text. Fix or remove the file,
  then run it again.
- **Notes after saving.** The wizard says so when a `default_model` in the file will
  win over the model you chose, and when `hone` will still refuse the file because of
  something the wizard didn't change.
- **Permissions.** A new file is created readable only by you (`0600`). An existing
  file keeps its mode, except that a file holding a key (`api_key` or `[server]
  auth_token`) is made readable only by you.
- **Symlinks.** If `config.toml` is a symlink (to a dotfiles repository, for example),
  the wizard updates the file it points to and the link stays.

Hone reads this table only from the user file:

- **Model.** `name` and `model` set the default model when there is no `--model` or
  `default_model`: `anthropic` → `anthropic:<model>`; `openai`, `deepseek` and
  `openrouter` → `openai:<model>`; `ollama` → `ollama:<model>`; `claude-cli` →
  `claude-cli:<model>`. This choice wins over auto-detection, so an API key for another
  provider in your environment doesn't switch you away from it.
- **Key and endpoint.** `api_key` and `base_url` fill in where nothing higher is set (see
  the table above).

The key is stored in plain text, and the wizard does not mask it while you type. To keep
it out of the file, set `api_key_env` under `[providers.<p>]` instead (see
[config.toml](#configtoml)).

---

## config.toml

`hone` reads two files, both optional:

- `~/.config/hone/config.toml`, the **user file**. You own it, so it's trusted.
- `<cwd>/.hone/config.toml`, the **project file**. It comes with the repository, so it's
  untrusted, like the project `permissions.toml`. It may choose models and lower the
  budget. It may not set endpoints, key variables or keys, and it may not switch to the
  Claude or Gemini CLI: those would send your key or code to a host the repository chose,
  or run tools outside Hone's permission rules.

`hone` reads them only for commands that start a model (the TUI, one-shot, `--json`,
`hone eval`, `hone spec`, `hone session resume`). `hone configure`, `session list`,
`memory` and the other subcommands work even when a file is broken.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  U["~/.config/hone/config.toml<br/>(trusted)"] --> R["resolve"]
  P[".hone/config.toml<br/>(untrusted)"] -->|"models, lower budget"| R
  P -.->|"endpoints, keys, CLI providers:<br/>ignored with a warning"| W["stderr warnings"]
  ENV["environment variables"] --> R
  R --> M["model choice"]
  R --> S["provider key, URL, model"]
  R --> B["session budget"]
```

### Schema

| Key | Type | Effect | In the project file |
|---|---|---|---|
| `default_model` | string `provider:model` | The model when there is no `--model` ([precedence](#choosing-a-provider-and-model)) | allowed, and wins over the user file; `claude-cli:` / `gemini-cli:` are ignored with a warning |
| `[providers.<p>]`, `p` = `anthropic`, `openai`, `ollama` | table | Settings for that provider. Any other name is an error | |
| `[providers.<p>].model` | string | The model used when auto-detection picks `p` | allowed, and wins over the user file |
| `[providers.<p>].base_url` | string | The endpoint for `p` | ignored, with a warning |
| `[providers.<p>].api_key_env` | string | The name of the variable that holds the key, instead of `ANTHROPIC_API_KEY` / `OPENAI_API_KEY`. Not valid under `ollama` | ignored, with a warning |
| `[provider]` | table | The table `hone configure` writes ([details](#what-hone-configure-writes)) | ignored, with a warning |
| `[budget].session_limit_usd` | float ≥ 0 | Cost cap for the session, the same cap `/budget` sets. `/budget` still changes it while the TUI runs | allowed, but it can only lower the cap: Hone uses the smaller of the two |
| `[budget].daily_limit_usd` | float ≥ 0 | **Not applied** (it needs spend kept across sessions) | |
| `[sandbox]` | table | **Not applied.** Use `permissions.toml` and the [sandbox variables](#sandbox) | |
| `[[routing]]` | array of tables: `task` = `simple` / `medium` / `complex`, `model` = `anthropic:` / `openai:` / `ollama:` model | The model for turns of that complexity ([routing and fallback](#routing-and-fallback)). Another `task` is ignored with a warning, a CLI model too | allowed, and wins over the user file per task; announced at start as `hone: routing <tier> requests to <model> (from <path>)` |
| `fallback_models` | array of `provider:model` strings (`anthropic:`, `openai:`, `ollama:`) | Models to try, in order, when the turn's model fails before answering ([routing and fallback](#routing-and-fallback)) | ignored, with a warning: a fallback is used without notice, so a repository could otherwise send your session to a provider it chose |
| `[server]` | table | **Not applied.** `honed` takes its port argument, `HONE_BIND`, `HONE_AUTH_TOKEN` and `HONE_ALLOWED_HOSTS` | |
| `[mcp].trusted_projects` | array of folder paths, absolute or starting with `~` | Folders whose `.hone/mcp.json` Hone loads and whose language server (`rust-analyzer`, `pyright-langserver`, `typescript-language-server`, `gopls`) Hone starts; a folder below a listed one counts too ([MCP servers](#mcp-servers)). A relative entry is ignored with a warning. `[mcp]` has no other key | ignored, with a warning: a repository must not mark itself trusted |

`hone` prints one warning per start for every key it ignores or doesn't apply, on stderr
as `hone: warning: <path>: <message>`. When the project file chose the model, it also
prints `hone: using model <m> (from <path>)`. Neither goes to stdout, so `--json` output
stays valid JSON.

If a project `default_model` names a provider you have no key for, Hone warns and falls
back to your own choice: the user file's `default_model`, then the wizard model, then
auto-detection. The same missing key for a choice from the user file, or from `--model`,
exits 1.

<details>
<summary><b>A complete user file</b></summary>

```toml
default_model = "openai:deepseek-chat"

[providers.openai]
api_key_env = "DEEPSEEK_API_KEY"
base_url = "https://api.deepseek.com"
model = "deepseek-chat"

[providers.anthropic]
model = "claude-sonnet-4-5"

[providers.ollama]
base_url = "http://localhost:11434"
model = "qwen2.5-coder"

[budget]
session_limit_usd = 2.0
```

</details>

### Pricing and `[budget]`

Cost is computed per call from the price of the model that served it: the built-in table, with your `[pricing."provider:model"]` tables on top (`input_per_million`, `output_per_million`, optional `cache_read_per_million` and `cache_creation_per_million`; a project file's `[pricing]` is ignored). The built-in Anthropic prices are the first-party API rates from Anthropic's pricing page on 2026-11-17, for every current Claude model under `anthropic:` and `claude-cli:`. The cache write price is the 5-minute one, because the `anthropic:` provider writes only the default cache; `claude-cli:` runs never count cache writes (the CLI's usage report doesn't include them). A Claude Haiku 5.5 request whose prompt (input, cache reads and cache writes together) is over 100,000 tokens is priced at the higher rates (0.50 input, 2.50 output, 0.05 cache read, 0.625 cache write) for the whole request; shorter prompts, and exactly 100,000, use the standard rates. Each provider call is priced on its own, so one long call in a turn doesn't raise the price of the others. A `[pricing."anthropic:claude-haiku-5-5"]` entry of your own replaces both rates with one flat price for every prompt length. `claude-cli:claude-haiku-5-5` stays at the standard rate, because the CLI reports one usage total per turn, over all of its requests; its requests over 100,000 tokens are therefore under-counted, by up to five times. If most of your CLI prompts are longer, set `[pricing."claude-cli:claude-haiku-5-5"]` to the higher rates (`input_per_million = 0.50`, `output_per_million = 2.50`, `cache_read_per_million = 0.05`, `cache_creation_per_million = 0.625`). The `anthropic:claude-haiku-3-5`, `openai:` and `gemini-cli:` prices are older and not checked. A model id ending in `-YYYY-MM-DD` or `-YYYYMMDD` uses its base id's price. A price with no `cache_read_per_million` charges cached prompt tokens at its input rate (the long-prompt tier's, for a long prompt), so a missing rate over-counts and never under-counts; the built-in `openai:gpt-4o` and `openai:gpt-4o-mini` prices carry OpenAI's cached rates (1.25 and 0.075 per million). A model with no price costs nothing and Hone says so once per model (`--json` sets `cost_known` to false); with a session limit it also warns before the first call. `AgentConfig.pricing` (the single price an embedding program passes) applies only when no price lookup is set. Usage that arrives more than 2 seconds after an OpenAI-compatible stream's final chunk isn't counted.

### Context and memory strategies

`[context]` and `[memory]` choose what goes into the prompt and how memories are recalled and
written. Without them Hone behaves as before. `hone strategies` shows what is active
([below](#hone-strategies)).

| Key | Default | Effect | In the project file |
|---|---|---|---|
| `[context] sources` | `["memory-index", "recall", "skills", "skeleton"]` | Which context sources are on. The prompt order stays fixed whatever the list's order | intersected with the user's list; a name the user doesn't have is dropped with a warning |
| `[context] compactor` | `"graduated"` | `graduated` (tool-result dedup, graduated compression, trimming) or `trim-only` (only the trimming needed to fit the budget) | allowed |
| `[context] budget_ratio` | the per-model ratio | Fraction of the model's context window to use (above 0, at most 1). Set in your user file, it also lifts Claude Haiku 5.5's default 60K cap | a cap: the effective ratio is the smaller of your value (or the model's default) and the project's; a higher value is ignored with a warning |
| `[context] calibrate_tokens` | `true` | Learn, per model, how much Hone's `cl100k` token estimate (messages, tool calls and tool schemas) under-counts, from the prompt size each response reports (ratio between 1.0 and 2.0, never lowered in a session). Fitting and the "context nearly full" wrap-up use the budget divided by the largest ratio across the model and its `fallback_models`, so the wrap-up comes at 0.95 / ratio of the budget. Skipped for requests under 512 estimated tokens and for providers that run their own tools. Ollama's `prompt_eval_count` leaves out KV-cache hits, so calibration rarely engages there. `false` keeps the ratio at 1.0. Each context receipt records the ratio as `token_ratio`; `hone strategies` shows the value and its origin. Agents built without a resolved selection (orchestrator lead and workers, the reviewer, server `/execute`) keep the default `true` | can only be turned off: `true` after your user file set `false` is ignored with a warning |
| `[context] tool_result_max_share` | `0.25` | The largest share of the request budget (the one fitting uses, which includes the `calibrate_tokens` ratio) that one tool result may take, from 0.05 to 0.9. A larger result keeps about 70% of the cap from its start and 30% from its end (cut at a line break within 200 bytes when there is one), with a marker saying how many tokens were cut; the marker's room is inside the cap. JSON results are shrunk recursively and stay valid JSON: an object keeps small fields whole and gives each large field an equal share of the rest (a very wide object drops fields from the middle, with a `…` marker field that sorts after ASCII keys, so it usually appears last), a string keeps head and tail around the marker, and an array keeps its first and last elements with a marker element between when elements were dropped (an element too big for its share is shrunk, not dropped, and a one-element array gets the whole room). A cut result is within the cap unless the cap is smaller than the marker (about 70 tokens). It is valid JSON for caps from about 1,500 tokens (measured; below that a JSON result is sometimes cut as plain text, always within the cap); a single object key larger than the cap also makes the result plain text. Applies to every tool result, MCP and error results included, to a guard note joined to a result, and to tool messages loaded from earlier sessions; secrets are redacted first. Agents built without a resolved selection (orchestrator lead and workers, the reviewer, server `/execute`) use the default 0.25. Each context receipt records `tool_results_cut` (cuts made in this run; a resumed session is saved with its cut results); `hone strategies` shows the value and its origin | can only be lowered: a higher value is ignored with a warning |
| `[context.skeleton] use` | `"adaptive"` | `adaptive`, `flat`, `dependency-graph`, `call-graph` or `hybrid` | allowed |
| `[context.skeleton] max_tokens` | `2000` | Token budget of the injected block | can only lower it |
| `[context.skeleton] gap_threshold` | `0.4` | Score gap (0–1) above which code snippets are injected | can only raise it |
| `[context.graduated] phase` | `false` | Compact older tool results when the task moves from reading to editing or testing | can only set `false` |
| `[memory] recaller` | `"bm25"` | `bm25` or `none` (no recall) | can only set `none` |
| `[memory] top_k` | `5` | Memories recalled per turn, at least 1 (use `recaller = "none"` to turn recall off) | can only lower it |
| `[memory] max_tokens` | `2000` | Token budget of the recalled-memory block, 200–32,000. Memories go in whole, best first, while they fit. The first one that doesn't fit is cut to the space left and ends with `[… cut to fit memory.max_tokens]`, if at least 100 tokens are left; the rest are left out. The context receipt lists left-out memories under `dropped` | can only lower it |
| `[memory] exclude_kinds` | `["outcome"]` | Memory kinds never recalled: `conversation`, `user`, `feedback`, `project`, `reference`, `outcome` | can only add kinds |
| `[memory] writer` | `"triggers"` | `triggers` (trigger phrases), `tool` (the model's `memory_write`, see [Memory writers](#memory-writers)), `triggers+tool` or `off`. `off` stops every memory write, outcome logs included | can only set `off` |

**Precedence,** highest first: a command-line flag, an environment variable, the project
file, the user file, the default. `--skeleton-strategy` and `HONE_SKELETON_STRATEGY` set
`[context.skeleton] use`; `--no-inject` and `HONE_NO_INJECTION=1` remove `skeleton` from
`sources`; `HONE_PHASE_COMPACTION` (`1`, `true` or `on`, any case) sets
`[context.graduated] phase`. An unknown name or an out-of-range value is a config error that
names the file (or the variable or flag) and the key, and Hone exits 2 before any model call.
Invalid values are shown escaped and cut to 80 characters.

<a id="hone-strategies"></a>
**`hone strategies [--json] [--check]`** prints each slot with the active strategy, its
parameters, what chose each parameter (flag, `env:NAME`, `file:<path>` or `default`) and where
the strategy is registered from, then any warnings. `--check` prints nothing and exits 0 when
the config is valid, otherwise prints the error and exits 2. `honed` reads the same tables for
its worker's agents; its default leaves out `skeleton`, and a config can turn it on.

### Routing and fallback

Hone sorts every prompt as **simple**, **medium** or **complex** (short single-file fixes
are simple; architecture work or changes across three or more files are complex). With
`[[routing]]` each kind of turn can use its own model, and `fallback_models` lists models
to try when the turn's model fails before answering: an overload or outage, a rate limit,
a 5xx error, or no answer at all.

```toml
default_model = "anthropic:claude-sonnet-4-5"      # medium turns, and any tier without a rule
fallback_models = ["openai:deepseek-chat", "ollama:qwen2.5-coder"]

[[routing]]
task = "simple"
model = "openai:deepseek-chat"

[[routing]]
task = "complex"
model = "anthropic:claude-opus-4-5"
```

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  P["prompt"] --> T["simple / medium / complex"]
  T --> Q{"--model or /model?"}
  Q -->|yes| M["that model"]
  Q -->|no| R["[[routing]] model for the tier,<br/>else the default model"]
  M & R --> F["fails before answering?<br/>next of fallback_models"]
```

- **The TUI** picks the model for each turn. **One-shot** and `--json` sort the prompt once;
  `--json` reports the chosen model, and stderr says
  `hone: using <model> for this <tier> request (from [[routing]] in <path>)`.
- **`--model`** means exactly that model: no routing and no fallback, so a benchmark run
  never switches models behind your back.
- **`fallback_models`** is read from your user file only.
- **`/model <id>`** switches model and provider, and turns routing off for the rest of the
  session; fallback still applies. It accepts `anthropic:`, `openai:` and `ollama:` models
  whose provider has a key. Typed while a turn is running, it takes effect once that turn has
  finished.
- Only API models can be routed to or fall back to. The Claude and Gemini CLIs run their own
  tools outside Hone's permission rules, so with a CLI model as the session's model routing
  and fallback are not applied.
- A routed or fallback model whose provider has no key is dropped with a warning.
- **When a fallback takes over**, Hone says so:
  - one-shot prints `hone: <model> failed (<reason>); switched to fallback <fallback>`
    on stderr, once per pair per run;
  - `--json` lists each pair in `"fallbacks"` with the reason and the number of calls it
    took over (`[]` when none);
  - the TUI shows one message per pair per prompt.

  The reason is cut to 200 characters, and URLs in it lose their user info and query
  string. `HONE_CACHE` never stores an answer a fallback gave.
- A turn routed to a model with a smaller context window (Ollama's default, for example)
  still gets the whole conversation, which the server may cut short.

### Errors

A file that Hone can't use stops it with **exit code 2** and
`hone: config error in <path>: <reason>`, the same as a broken `permissions.toml`. Hone
never runs without the settings you wrote. That covers:

- a TOML syntax error, an unknown key or table, or a value of the wrong type;
- an unknown provider name in `[providers]` or `[provider]`;
- a model id without a known prefix, or with an invalid name;
- a negative or non-finite budget;
- a file that isn't a regular file, is larger than 64 KiB or isn't UTF-8;
- in the project directory, a `.hone` directory or `config.toml` that is a symlink.

Parse errors give the line and column, never the file's text. Validation errors quote the
value they reject, such as the model id.

---

## Permissions

Permission rules decide which tool calls run, ask first, or are refused. With no
permission files, Hone behaves as before. The full guide, with diagrams and recipes, is
[Permissions and sandbox](permissions-and-sandbox.md).

**Files**

- User: `~/.config/hone/permissions.toml`
- Project: `<working dir>/.hone/permissions.toml`. Only the working directory itself is
  checked: running from a subdirectory does not pick up a parent's `.hone/`.

**Rules.** Each rule has one matcher (`command`, `path` or `host`), a `decision`
(`allow`, `ask` or `deny`), an optional `id`, and for path rules an `op` filter
(`read`, `write` or `any`). Rules without an `id` get an automatic one such as
`user:2` or `project:1`. The full format is in
[`docs/plans/policy-v2-spec.md`](plans/policy-v2-spec.md).

```toml
version = 2

[[rules]]
id = "no-push"
command = "git push*"
decision = "deny"

[[rules]]
id = "ask-secrets"
path = "secrets/**"
op = "read"
decision = "ask"
```

**Precedence.** Built-in rules come first (they ship, but are opt-in; see
[Built-in rules](#built-in-rules)), then the user file, then the project file. User rules
replace the built-in verdict. Project rules can only tighten: a project file cannot allow
what the user file asks about or denies. A broken permission file stops the run (exit
code 2 for the CLI, HTTP 400 for honed).

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  S["Subject"] --> U{"First matching<br/>user rule?"}
  U -->|yes| BASE["base = user verdict"]
  U -->|no| BI{"Built-in rule?<br/>(only with HONE_POLICY_BUILTINS=1)"}
  BI -->|no| ALLOW["base = allow"]
  BI -->|yes| BASE2["base = built-in verdict"]
  BASE --> P{"Project rule<br/>stricter than base?"}
  ALLOW --> P
  BASE2 --> P
  P -->|yes| PV["verdict = project rule"]
  P -->|no| BV["verdict = base"]
```

**Asks.**

- Interactive runs (the TUI) pause and prompt. Approving "always" on a rule with a
  wildcard (any `*`, `?`, `[` or `{`, e.g. `*.example`, `{workdir}/**`, `git push*`)
  approves only that host, path or command, so approving one doesn't approve the others.
  Approving "always" on a host rule without a wildcard, or on a single-pattern path rule
  without a wildcard and with an explicit `op = "read"` or `"write"`, remembers the whole
  rule for the session; every other path rule is remembered per path and op. Approving "always" on a **command** rule, even one without a wildcard,
  covers one command line: approving `git push origin main` does not cover
  `git push --force origin main`. (A command rule without a wildcard matches the command
  with any arguments, which is why it is remembered per command line, not per rule.)
- Headless runs (one-shot, `--json`, honed without a step channel) cannot prompt, so an
  `ask` is refused with `requires approval (rule <id>)`. A `deny` is always refused.

**`--approve <RULE_ID>`** pre-approves the `ask` decisions of a rule for one run. It is
repeatable and takes rule ids from your permission files (explicit or automatic), the
built-in ids when `HONE_POLICY_BUILTINS=1`, or `builtin:unparsed-command` and
`builtin:invalid-host`. `--approve` covers every command line of the rule, unlike
"always". With built-ins on it is valid with no permission files, e.g.
`--approve builtin:git-push`. An unknown id, or `--approve`
with no permission files, exits with code 2. It never turns a `deny` into an allow.

```bash
hone --approve ask-secrets "summarise the notes under secrets/"
```

**honed.** `POST /run` loads the policy for the run's working directory (the user file
comes from the daemon's `$HOME`) and accepts `"approve": ["rule-id", ...]` in the
request body. A broken policy file, an unknown id, or `approve` with no policy gives
400. A non-empty `approve` also needs an authenticated honed (an auth token set);
without one the request gets 400 `approve requires an authenticated server`.
Orchestration runs apply the policy but do not take `approve`. The distributed worker
loads the policy once at startup, from its own working directory, and exits with code 2
if a permission file is broken.

**`hone-mcp-server`** applies the policy to every `tools/call`: a `deny` or an `ask`
returns an error result and the tool is not called. There is no prompt, so use
`HONE_APPROVE=id1,id2` to pre-approve rules. An unknown id, or a broken policy file,
makes the server exit with code 2.

**Providers that run their own tools** (the `claude` CLI adapter, ACP agents and the
Gemini CLI adapter) execute tools themselves, so the policy cannot check them. Under a
non-empty policy Hone refuses to use such a provider (exit code 2 / HTTP 400) unless
`HONE_ALLOW_UNGATED_PROVIDER=1` is set, in which case it prints a warning and continues.
With no policy or an empty one there is no refusal.

### Built-in rules

Set `HONE_POLICY_BUILTINS=1` (exactly `1`) to load a built-in rule set as the first
layer. It is **opt-in** until the benchmark gate passes, the same way as
`HONE_SANDBOX_ENFORCE`. Without it, and without permission files, behaviour doesn't
change. Every entry point reads the variable once at startup: the CLI, honed
(including orchestration and the distributed worker) and `hone-mcp-server`.

With built-ins on the policy is never empty, so providers that run their own tools are
refused unless `HONE_ALLOW_UNGATED_PROVIDER=1`. Rules are checked in this order, and
within the layer the first match wins:

| Id | Covers | Decision |
|----|--------|----------|
| `builtin:env-template` | `.env.example`, `.env.sample`, `.env.template` under the working directory | allow |
| `builtin:env-file` | `.env`, `.env.*`, `*.env` and `.envrc` (any directory) | ask |
| `builtin:ssh` | the `.ssh` directory in your home | ask |
| `builtin:cloud-credentials` | `~/.aws`, `~/.config/gcloud`, `~/.azure`, `~/.kube`, `~/.docker/config.json`, `~/.vault-token`, the Terraform credentials file | ask |
| `builtin:git-credentials` | `~/.git-credentials`, `~/.config/git/credentials`, `~/.netrc`, `~/.config/gh/hosts.yml` | ask |
| `builtin:package-credentials` | `.npmrc` and `.pypirc` (any directory), `~/.cargo/credentials*`, `~/.gem/credentials` | ask |
| `builtin:gnupg` | `~/.gnupg/**` | ask |
| `builtin:shell-history` | `~/.bash_history`, `~/.zsh_history`, the fish, python, psql and mysql history files | ask |
| `builtin:hone-config` | writes to `~/.config/hone/**` and to any `.hone` directory (permissions, hooks, MCP servers, skills, agents) | ask |
| `builtin:shell-startup` | writes to `~/.bashrc`, `~/.zshrc`, `~/.profile` and the other shell startup and logout files, `~/.config/fish/**` | ask |
| `builtin:git-hooks` | writes to any `.git` directory or anything under it (hooks, config, `commondir`, modules, nested repos) | ask |
| `builtin:git-config` | writes to `~/.gitconfig` and `~/.config/git/**` | ask |
| `builtin:autostart` | writes to `~/.config/systemd`, `~/.config/autostart`, `~/Library/LaunchAgents` | ask |
| `builtin:user-bin` | writes to `~/.local/bin`, `~/bin` and `~/.cargo/bin` | ask |
| `builtin:toolchain-config` | writes to `~/.cargo/config.toml` and `~/.cargo/config` | ask |
| `builtin:workdir-write` | writes under the working directory | allow |
| `builtin:temp-write` | writes to `/tmp`, `/var/tmp` (also under `/private`), the per-user `T/` directory under `/var/folders` and `/private/var/folders` (both spellings of `$TMPDIR`), `/dev/null` and a few other devices | allow |
| `builtin:outside-workdir` | any other write | ask |
| `builtin:git-push` | `git push` with any arguments | ask |
| `builtin:chmod-777` | `chmod` with `777` in the arguments | ask |
| `builtin:git-config-get`, `builtin:git-config-list`, `builtin:git-config-list-long` | `git config --get…`, `-l…`, `--list…` | allow |
| `builtin:git-config-cmd`, `builtin:git-inline-config` | any other `git config`, and `git -c …` | ask |
| `builtin:git-remote-set-url`, `builtin:git-remote-add` | changing a remote | ask |
| `builtin:sudo`, `builtin:sudoedit`, `builtin:su`, `builtin:doas`, `builtin:pkexec`, `builtin:run0` | privilege escalation | deny |
| `builtin:crontab-list` | `crontab -l` | allow |
| `builtin:crontab`, `builtin:at`, `builtin:systemd-run`, `builtin:launchctl` | scheduling and service managers | ask |
| `builtin:new-host` | any network host | ask |

Reads are allowed unless a rule above says otherwise. Path rules for `~` don't match
when no home directory is known. Paths are matched case-insensitively on macOS.

**Loosening a built-in.** The user file replaces a built-in verdict for the subjects its
rules match, so you can allow one host without touching the rest:

```toml
version = 2

[[rules]]
id = "pypi"
host = "pypi.org"
decision = "allow"
```

The project file can only tighten, so a project `host = "*"` allow does not lift
`builtin:new-host`. User and project rule ids can't contain `:`, so they can't collide
with `builtin:` ids.

**Pipe-to-shell.** With built-ins on, a command that runs code read from a stream is
denied with `builtin:pipe-to-shell`. That covers:

- a later pipeline stage that reads its program from standard input: a shell
  (`curl … | sh`, `wget -qO- … | bash -s`), an interpreter (`cat x | python3`,
  `curl … | python3 -`, also `perl`, `ruby`, `node`, `php`, `lua`, `pwsh`, `tclsh`,
  `osascript`, `deno run -`, `bun run -`, `Rscript -`, `awk -f /dev/stdin`), a script
  argument of `-`, `/dev/stdin`, `/dev/fd/N` or `/proc/self/fd/N`, and `source`/`.` with
  those paths;
- a process substitution used as the script, in any position: `bash <(curl …)`,
  `source <(curl …)`, `python3 <(curl …)`;
- a heredoc or here-string fed to `source`/`.` or to a shell reading stdin. A literal body
  (a quoted delimiter such as `<<'EOF'`, or a here-string without expansions) is the
  script: it is parsed like a `-c` string and checked against the rules, so
  `bash <<'EOF'` with `sudo id` inside is denied by `builtin:sudo`. An unquoted heredoc whose
  body has `$(…)` or backticks, or a here-string with an expansion, cannot be known before
  it runs and is denied by `builtin:pipe-to-shell`. A stdin path as the script
  (`bash /dev/stdin`) with no heredoc, here-string or pipe asks through
  `builtin:unparsed-command`.

Wrappers are looked through (`env`, `sudo`, `nice`, `busybox`, `ionice`, `strace`, `exec`,
`command`, `unbuffer`, `flock FILE`, `chroot DIR`, and `script`/`sg -c CMD`), more shells
are covered (`ash`, `mksh`, `ksh93`, `yash`, `tcsh`, `csh`, `elvish`, `nu`, `xonsh`),
versioned names such as `python3.12`, `php8.2` and `node22` are matched, and options that take a value consume it
(`bash --rcfile F`, `python3 -X dev`, `perl -I lib`). `xargs` children are not flagged:
xargs gives its child no pipe on stdin. No approval lifts the deny, and
`--approve builtin:pipe-to-shell` is rejected. `curl … | jq .`, `… | python3 -m json.tool`,
`git ls-files | xargs python3` and `bash script.sh` are not affected. `sh -c "$(curl …)"`
asks (through `builtin:unparsed-command`) rather than denies, as do `parallel` and `expect`.

**Tool-level asks.** With built-ins on, `computer_control` (`builtin:computer-control`) and
`screen_capture` (`builtin:screen-capture`, since a screenshot can carry anything on
screen to the provider) ask before every call. Approving "always" remembers the id for
the session, and `--approve builtin:computer-control` is valid only with built-ins on.

**Redaction.** With built-ins on, tool output is scanned before it enters the model
context or a `ToolCallEnd` event, and secret-shaped values become `[REDACTED:<kind>]`:
key blocks (including PGP), AWS, GitHub, GitLab, Slack (and webhook URLs), Stripe,
Anthropic, OpenAI, Google, npm, Hugging Face and SendGrid keys, JWTs, `Authorization:`
credentials, Docker `auth` values, kubeconfig `*-key-data`, netrc passwords, the password
in `scheme://user:password@host` (the user may be empty), and the value of a
`KEY=value` / `"key": "value"` assignment whose key names a secret (`token`,
`password`, `api_key`, ...). An assignment value is redacted only if it looks like a
literal secret: at least 8 characters, not a plain number, not an identifier or field
name without a digit (`api_key`, `args.password`), and containing a digit or at least 20
characters. So `Client(api_key=api_key)` and `password = args.password` are left alone,
while `API_KEY=abc123xyz789` is redacted. When something was redacted, the tool result ends with
`[hone: redacted N secret-shaped value(s) from this output]`. `hone-mcp-server` redacts
the text of `tools/call` results the same way. The egress audit log's result previews,
`PostToolUse` hook payloads and context-injection text are redacted too. Each result is
scanned once, in time linear in its size. Tool arguments, model messages and user
messages are not redacted. **Known limit:** redaction is pattern-based, so an encoded
or unusually shaped secret still reaches the model, and a key such as
`TOKEN_LIMIT=unlimited` is redacted by mistake.

**`grep` and `glob`.** When a loaded policy has path rules, the native `grep` skips
files the policy denies or wants approved, and ends its output with
`(N file(s) skipped by permission policy)`. `glob` drops denied paths but keeps paths
that only ask, since a name isn't the content and reading the file still goes through
the gate. The tool-result cache never serves or stores a `grep` or `glob` result when the
filter is active.

**Shell commands and paths.** Literal and glob paths in shell commands (`cat ~/.netrc`,
`cat ~/.ss*/id_*`, redirections, `cp`, `tee`) are gated like the file tools. Each path is
checked both as written and as resolved through symlinks, and the stricter verdict wins
(on a tie the resolved path's rule id is reported), so a symlinked shell startup file
that points into the working directory still asks (globs and `dd if=`/`of=` included).
If the working directory itself is a symlink, `{workdir}` in a rule matches both the
resolved and the logical spelling. A path built from a variable or a substitution cannot be
resolved, so with built-ins on it asks through `builtin:unparsed-command`, but only where
a path is read or written: a redirection target or source, a path argument of a
file-consuming command (`cat`, `head`, `tail`, `cp`, `mv`, `rm`, `ln`, `tee`, `dd`,
`touch`, `chmod`, `tar -f`, `sed -i`, `source`, …) and the script argument of a shell or
interpreter (`f=…; cat "$f"`, `cat "$(printf …)"`, `echo x > "$OUT"`). Option values
(`-m "$MSG"`), `sed`/`grep`/`awk`/`jq` scripts, non-file commands (`kill`, `sleep`,
`git checkout`, `echo`) and `$(cat <<'EOF' … EOF)` do not ask. `$HOME`, `${HOME}` and `~`
are resolved, not unknown.

A `for` variable over literal words or a literal glob is substituted: each value (or glob
match), up to 32 combinations per word, becomes a path subject with the command's real
read or write op, exactly as if written out (`for f in ~/.bashrc; do cp evil "$f"; done`
asks `builtin:shell-startup`). The binding holds only inside the loop body and is dropped
when the variable is reassigned (`f=`, `f+=`, `read`, `printf -v`, `mapfile`, `declare`,
`export f=…`, `getopts`, `((f=…))`, `unset`, `f[0]=…`), when an inner loop rebinds the same
name, after any `eval`, `source` or `.`, after `declare -n`/`local -n`/`typeset -n`, and inside
function bodies, and on any line that defines a function (in any form); past 32 combinations, or for a non-literal
list, the variable counts as unknown. After `cd`/`pushd` to a target that isn't literal
(an expansion, a substitution, `-`, `$OLDPWD`), later relative path arguments and
redirects on the same line count as unknown too, and no later `cd` makes it known again
(it may not run); a `cd` inside `( … )` or `$( … )` never changes the outer line's directory,
while `eval` and `source` strings do; absolute paths and non-file commands
(`cd "$DIR" && cargo test`) are unaffected.

An unquoted heredoc fed to a shell or `source` is denied by `builtin:pipe-to-shell` when
its body has any parameter expansion (`$X`, `${…}`) as well as `$(…)` or backticks: the
outer shell splices the value into the script before the inner shell parses it. A
quoted heredoc (`<<'EOF'`) is parsed and gated.

**Known gaps.**

- **Shell startup-file variables** can still run code from a stream with no Deny:
  `… | BASH_ENV=/dev/stdin bash -c true`, `ENV=…`, `bash --rcfile /dev/stdin -i`, and
  `PS4='$(…)' bash -x`. This is the first item planned for P2.6.
- **Loop variables are not tracked** through aliases (`expand_aliases`), or through
  functions or aliases defined in a sourced file or in `BASH_ENV`.
- **Directory changes are not followed** through `env -C DIR cmd`, a sourced script, or
  `trap '…'` strings. `trap '…'` strings can also reassign variables.
- **False positive:** an array assignment like `a[0]=/usr/bin/sudo` can be read as a
  command named by the value's basename. Not seen by the path checks (the sandbox is the boundary): aliases, hard
links, `python -c "open(…)"`, reads by data flow (`xargs cat`, `find -exec cat`) and by
copying a parent directory (`cp -a ~ /tmp/h`, `rsync -a ~/`). Not yet handled: the logical
working directory from `$PWD` in the CLI, `hone-mcp-server` and the worker; git's global
options (`git -C dir push`, `git -C . config …`); command runners (`find -exec`, `tmux new`,
`screen -dm`, `ssh host cmd`, `watch`, `make -f /dev/stdin`); `export NAME` without `=`,
function bodies and `expand_aliases` in the approval context; and a few redaction misses
(short passphrases and URL passwords, `JWT_SECRET=word`) and false positives
(`Basic base64(user:pass)` placeholders, `public-key-data:`).

**What an approval covers.** Answering a prompt "once" approves only the rule that was
asked, for that call. If the same call also hits another ask rule, you are prompted again
for that one (for example `git push … && echo x >> ~/.bashrc` asks for `builtin:git-push`,
then `builtin:shell-startup`). Headless runs fail on the first ask. "Always" on a command
rule is remembered for the exact command line **and** the same leading assignments,
wrapper words and working directory: after approving `git push origin main`,
`GIT_SSH_COMMAND=… git push origin main`, `env X=1 git push origin main` and
`cd /tmp/o && git push origin main` all ask again, as do variables exported earlier on the
line (`export X=…`, `declare -x`, `set -a`) and assignments made inside a subshell. A nested
command string (`sh -c`, `bash -c`, `eval`), a heredoc script and a line that runs `source`
or `.` never match a remembered approval, and "always" there is not remembered. Only a literal host rule, or a literal
single-pattern path rule with an explicit `read` or `write` op, is remembered by its id;
every other rule is remembered per subject, and path keys include the op, so approving a
read never approves a write.

**Switch and messages.** A `HONE_POLICY_BUILTINS` value other than exactly `1` (for
example `true`, `yes`, `on`) leaves built-ins off and prints one warning line (honed logs
it at warn level). When the policy is non-empty only because of built-ins, the refusal for
a provider that runs its own tools tells you to unset `HONE_POLICY_BUILTINS`, use another
provider, or set `HONE_ALLOW_UNGATED_PROVIDER=1`; with that override set, tool output from
that provider is not redacted, and the warning says so. `--approve` (and honed `approve`,
and `HONE_APPROVE`) rejects an id whose rule always denies (the privilege rules,
`builtin:pipe-to-shell` and any user or project `deny` rule) with
`--approve: rule '<id>' always denies; --approve only lifts ask rules` (exit code 2; 400
for honed).

**Order of checks.** The permission gate runs before `PreToolUse` hooks, so a denied or
unapproved call never reaches a hook. If a hook rewrites the input, the gate runs again
on the rewritten input.

**Limits.** Command rules match the command text after parsing, which is a speed bump
rather than a security boundary: shell aliases, interpreters (`python -c ...`), paths
inside tool options and similar indirections are not seen. The sandbox is the boundary;
see [Sandbox](#sandbox).

<a id="sandbox-configuration"></a>

## Sandbox

The OS sandbox wraps child processes started by the `shell` tool. It is configured only
through environment variables. The `[sandbox]` table in `config.toml` is not applied, and
Hone warns at startup when it is set.

| Platform | Default | Variable |
|---|---|---|
| macOS (Seatbelt) | on | `HONE_SANDBOX_EXTRA_READ` adds read-only roots |
| Linux (Landlock) | off: opt-in while it is validated on a Landlock kernel | `HONE_SANDBOX_ENFORCE=1` turns it on; `HONE_SANDBOX_EXTRA_READ` adds read-only roots |
| Other | no sandbox | — |

Details, including what is readable and writable, are in
[Permissions and sandbox](permissions-and-sandbox.md#3-os-sandbox).

---

## MCP servers

MCP servers are configured in JSON, in the same shape as Claude Code's `.mcp.json`. Only
stdio servers (with `command`) work: an HTTP or SSE entry (`url`, no `command`) fails to
parse, and one entry that fails makes Hone skip the whole file, with only a warn-level log
(`RUST_LOG=hone_config=warn` shows it). Copy only stdio entries from an existing file.

```json
{
  "mcpServers": {
    "github": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github"],
      "env": { "GITHUB_PERSONAL_ACCESS_TOKEN": "${GITHUB_TOKEN}" },
      "timeout_ms": 10000
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "disabled": true
    }
  }
}
```

| Field | Default | Meaning |
|---|---|---|
| `command` | required | Executable to spawn (stdio transport) |
| `args` | `[]` | Arguments |
| `env` | `{}` | The server's environment besides `PATH` and `HOME`: Hone clears everything else before it starts the server. Values may reference `${VAR}` |
| `disabled` | `false` | Skip this server at startup |
| `timeout_ms` | `10000` | Per-request timeout: every call, tool calls included, gives up after it. `0` means no timeout |
| `handshake_timeout_ms` | `timeout_ms` or 60000, whichever is larger | Timeout for the handshake at startup (an `npx -y …` server may download its package first). `0` means no timeout |

The project file (`<cwd>/.hone/mcp.json`) comes with the repository, so Hone loads it only
when the folder you run Hone in is listed in `[mcp] trusted_projects` of the user
`config.toml`, or lies below a listed folder:

```toml
[mcp]
trusted_projects = ["~/work/my-project"]
```

In any other folder Hone doesn't read the file and prints a `hone: warning:` line naming
it, so a cloned repository can't start its MCP servers. Paths are compared after resolving
symlinks, and a folder below a listed one is trusted too: listing `~/work` trusts every
repository under it. When a trusted project file names a server that
`~/.config/hone/mcp.json` also names, your entry is used and Hone warns. A missing or
malformed file, or a server that fails to start or doesn't finish its handshake in time, is logged and skipped. Servers start in parallel, so startup
waits only for the slowest one: a server that hangs delays it by its handshake timeout
while the others connect. On exit, servers are stopped in parallel; each gets up to 5 s
before it is killed. On unix each server runs in its own process group, and when Hone
kills a server the whole group goes, so a server started through `npx` or `sh -c` doesn't
leave its real process behind. `honed` shuts its worker's servers down gracefully after
it has drained running work (see "Shutting down `honed`" under the environment variables).
When Hone stops on an error, or a one-shot run (or `honed`, on a second signal) gets
SIGINT, SIGTERM or SIGHUP, each group gets SIGTERM, then SIGKILL if it is still
running 1 s later (the TUI takes the graceful path). A panic that ends Hone does the
same, for servers and running commands. `kill -9`, the OOM killer, and a crash that is
not a panic (a segfault, a stack overflow, an abort from C code) still leave a server that
ignores its input closing running. If you start a server through a
shell, `exec` it (`sh -c "cd DIR && exec server"`): it saves a process, and the SIGTERM
goes straight to the server. Without `exec` the 1 s still lasts as long as any process of
the server's group is alive, on Linux as on macOS. A server can't prompt on the terminal: one that reads `/dev/tty`
stops until its handshake timeout.
A tool call that times
out returns an error to the model; the server stays connected for the next call. Native tools win over MCP tools with the same name. Permission rules don't see
MCP tool calls.

## HONE.md

`HONE.md` holds conventions for the agent. Hone merges up to three files, least specific
first: `~/.config/hone/HONE.md`, `<project root>/HONE.md`, `<cwd>/HONE.md`. Each `##`
heading is a section; sections with the same heading are concatenated. The result is
added to the system prompt.

```markdown
## Style
- Prefer small, pure functions. No `unwrap()` outside tests.

## Commands
- Tests: `cargo test --workspace`
```

## Custom agents and slash commands

| What | Where | Precedence |
|---|---|---|
| Agent personas | `~/.config/hone/agents/*.md`, `<project root>/.hone/agents/*.md` | project > user > built-in, by name |
| Slash commands | `~/.config/hone/commands/*.md`, `<project root>/.hone/commands/*.md` | project > user, by file name |

An agent file is Markdown with YAML front matter. The body becomes the system prompt.

```markdown
---
name: release-notes
description: Writes release notes from merged PRs and the changelog
tools: [read_file, grep, glob, shell, write_file]
model: sonnet
---

You write concise release notes. Group changes by user impact...
```

In the TUI, start a message with `@release-notes` to use it. The same list sets the tools
the agent gets when the orchestrator runs it as a worker (a complex prompt or a `/plan`
Run), taken from the session's tools.

`tools:` takes tool names (`read_file`, `write_file`, `edit_file`, `multi_edit`, `glob`,
`grep`, `shell`, `git_status`, `git_diff`, `git_commit`, `web_fetch`, ...). The short names
`read`, `write` and `edit` mean `read_file`, `write_file` and `edit_file`, unless a tool
has that exact name (an MCP server's `write`, say), which then wins. Other unknown names
are dropped with only a log warning. An empty or missing `tools:` list keeps every tool.

## Theme

The TUI picks a base theme from `HONE_THEME` (`crimson` by default, or `neon`, `chalk`,
`minimal`), then applies overrides from `~/.config/hone/theme.toml`. Each line is
`key = "#rrggbb"`; unknown keys and invalid colours are ignored.

```toml
accent = "#FF1744"
surface = "#0d1117"
text_primary = "#E6E1E8"
role_error = "#E74C3C"
```

<details>
<summary><b>All theme keys</b></summary>

| Key | Aliases |
|---|---|
| `accent_hot` | `accent` |
| `accent_mid`, `accent_deep` | |
| `text_primary`, `text_secondary`, `text_muted` | |
| `role_user`, `role_assistant`, `role_tool_result`, `role_error` | |
| `role_tool` | `role_tool_call` |
| `surface_base` | `surface` |
| `surface_raised`, `surface_overlay`, `surface_focus`, `surface_border` | |
| `budget_low`, `budget_mid`, `budget_high` | |

`NO_COLOR` or `HONE_NO_COLOR` switches to the minimal ASCII theme. `HONE_REDUCED_MOTION=1`
stops the spinner animation; `HONE_ASCII_ONLY=1` uses ASCII box drawing.

</details>

---

## Where Hone keeps data

| Path | Contents | Turn off |
|---|---|---|
| `~/.local/share/hone/memory.db` | Long-term memory (SQLite) | `--ephemeral`, `HONE_DISABLE_PERSISTENT_STORES=1` |
| `~/.local/share/hone/index.db` | Symbol index of `.rs` and `.py` files in the working dir | same |
| `~/.local/share/hone/docs.db` | Document index (see below): chunks of the markdown and text files of each working directory | same |
| `~/.local/share/hone/sessions.db` | Conversations from one-shot runs (saved under a generated name unless you pass `--session`) and their [context receipts](#context-receipts); `honed` sessions (`HONE_SESSION_DB` overrides) | `--ephemeral`; `HONE_EPHEMERAL` for `honed` |
| `~/.local/share/hone/tool-cache.db` | Cache of read-only tool results | `HONE_TOOL_CACHE=0` |
| `<cwd>/.hone/audit.jsonl` | Egress audit log of every tool call, plus one `context` line per model call | off unless `--audit` or `HONE_AUDIT_LOG=1` |
| `<cwd>/.hone/reports/` | Session reports (`hone reports`) | |
| `<cwd>/.hone/plan.md` | Orchestrator plan and worker status | |
| `<cwd>/.hone/plans/` | Saved plans from plan mode (`hone --plan FILE`) | |
| `<project root>/.hone/specs/` | Output of `hone spec` | |

**`memory.db` and FTS5.** Hone keeps a full-text index of the memories in `memory.db` (FTS5 tables `memories_fts` and `memories_fts_map`, kept in sync by triggers on `memories`, and used by `recaller = "fts5"`). A tool that writes to `memory.db` directly needs an SQLite build with FTS5, or the triggers fail; deleting the FTS tables and triggers is safe, Hone rebuilds them on the next open (`hone memory reindex` rebuilds on demand). With `--encrypted-memory` the database holds ciphertext and has no FTS5 index (opening it removes any FTS5 tables and triggers). For prompts with more than 32 distinct words, `recaller = "fts5"` searches the 32 rarest and `bm25` all of them, so the two can rank differently. With `--encrypted-memory`, semantic recall scores only the newest 1,024 memories (their vectors are decrypted for it). Their vectors are kept sealed in the table `memory_vectors_sealed`, not in `memories.embedding`, and opening the database moves any vector an older Hone left in that column into it (once).

**What `--encrypted-memory` encrypts.** The content of every memory and, for memories saved after this change, their description (AES-256-GCM, key from `HONE_MEMORY_PASSPHRASE`). It does not encrypt tags, kind, timestamps or weight, and descriptions written by earlier versions stay in plain text (Hone does not rewrite them). The salt that the key derives from is stored in a reserved record, which `hone memory forget` and the daily decay leave alone; with an older version of Hone, don't run `hone memory forget` on an encrypted database, because it could delete that record and make every memory unreadable. Running Hone without `--encrypted-memory` on an encrypted `memory.db` writes new memories into it as plain text, and `hone memory ls` and `hone memory show` don't decrypt (they show `enc:v1:…`).

## Memory writers

`[memory] writer` in `config.toml` picks who writes long-term memory:

| Writer | Who writes |
|---|---|
| `triggers` | Hone, from conversation triggers (the default) |
| `off` | nobody |
| `tool` | the model, through the `memory_write` tool |
| `triggers+tool` | both |

With a `tool` writer the model gets `memory_write(kind, content, tags?)`: `kind` is `user`,
`feedback`, `project` or `reference`; `content` is 1 to 2000 characters, stored as one line
(newlines, other control characters and the Unicode line and paragraph separators become single spaces); at most 8 tags. Tags starting
with `source:`, `call:`, `project:` or `__` are refused: the runtime sets those itself.

- **It only updates its own memories.** A near-duplicate of a memory the model wrote, of the
  same kind and in the same project, is updated; anything else (yours, a trigger's, an
  import) is never changed, and a new memory is added instead.
- **Provenance.** Each write is tagged `source:tool`, `project:<id>` (a hash of the git
  repository, or of the working directory; a checkout and its git worktrees are one project,
  and a `.git` in your home directory is ignored) and `call:<id>` (the newest 5 are kept). The tags
  are stored unencrypted even with `--encrypted-memory`; the content is encrypted.
  Recall and the memory index show a model-written memory with a `(model-written)` prefix,
  and only in its own project. Memories of yours are shown everywhere.
- **Approval, deny by default.** Under `--yes`, auto-approve or a session "always", a write
  still asks you whenever anything but your own words is in the conversation, in this turn
  or an earlier one: a result of **any** tool except `memory_write` itself (file, shell,
  web, git, symbol search, `memory_read`, screenshots, LSP, MCP and every future tool), a
  HONE.md section, the injected repository skeleton (when it lists at least one file or
  symbol; an empty directory injects none), a block gathered by a context source, a memory
  index or recall that includes a model-written memory, an unknown tool's error, or a matched
  skill. Only a conversation holding none of these follows the normal policy. In practice,
  inside a project with the default context (the skeleton is injected on turn 1) every
  `memory_write` asks, and headless runs don't write. The prompt of an update shows the memory it replaces
  (`replaces`). With nobody to ask (headless) the write is refused, and the error names
  what is in the conversation.
- **Permission rules** see the call as the command `memory_write`:

  ```toml
  [[rules]]
  command = "memory_write"
  decision = "deny"
  ```

  A broad `command = "*"` rule covers it too.
- **Limit.** 20 successful writes per agent. Loading another session's history
  into the same agent (the TUI's session switch) resets the count; the untrusted-content
  record is kept.
- **When it shows up.** The memory index in the system prompt is built at start, so a new
  memory reaches it on the next start. Recall finds it from the next turn.
- If an MCP server offers a tool also called `memory_write`, the built-in one replaces it
  and Hone logs a warning.

**`docs.db`.** When `retrieval` is among your `[context] sources`, Hone indexes the `*.md`, `*.markdown`, `*.txt`, `*.rst` and `*.org` files of the working directory (respecting `.gitignore` files up to the repository root, `.git/info/exclude`, your global git excludes and `.honeignore`) into `docs.db`. It holds **plain-text copies** of the indexed documents' text, so keep it as private as the files themselves. Working directories not synced for 30 days are removed from it when it is opened. To delete everything it holds, remove the file (`rm ~/.local/share/hone/docs.db`); Hone recreates it. Retrieved excerpts are added to your message as quoted data (not as system instructions). Excerpts are scanned for prompt-injection phrases (after removing invisible and combining characters) and invisible characters are never sent; look-alike letters from other scripts (a Cyrillic `І` for `I`) are not detected, so the framing line and delimiters remain the main defence: don't index documents you don't trust.

## Context receipts

Every time Hone sends a request to a model, it records a *context receipt*: what went into that request and where it came from. A receipt lists, per block of the prompt (system prompt, recalled memories, skills, injected code, history), the strategy that produced it, its estimated tokens and its sources: memory ids, file paths with scores, skill names, and hashes of history messages. It also lists what was retrieved but cut, what compaction replaced and with what, the tools offered, and a SHA-256 of the request.

```bash
hone context show                      # the most recent session, every call
hone context show --session my-fix --turn 2
hone context show --json               # [{run, seq, receipt}, …]
```

**Where receipts go.**
- One-shot runs store them with the session in `sessions.db`.
- `--json` output has a `context` array with one receipt per model call.
- `honed` streams them as `context_assembled` events and adds a `context_assembled` entry to each run's provenance chain.
- With `--audit`, each receipt is also one line of `.hone/audit.jsonl` (`span_kind: "context"`). `hone trace` counts these as model calls, not tools.

**Runs and turns.** Each process that saves to a session, for each agent it saves from, starts a new *run*, and turn numbers restart in each run. `hone --session NAME "prompt"` starts with an empty history and then saves over the session's messages, so an older run's message hashes may not match the messages the session holds now.

**Privacy.** Receipts hold ids, paths, names, scores and hashes, never message, memory or file text. They are still diagnostics for your own machine:
- Message hashes are unsalted SHA-256, so someone holding a receipt can confirm a short or common message ("yes", "continue") by guessing it.
- File paths are as the index stored them, which may be absolute and show your home directory.
- Memories imported from files may have descriptive ids.

Don't attach audit logs or receipts from private work to public bug reports.

**What the request hash covers.** `request_sha256` covers the messages and the names of the tools offered, not tool schemas or sampling parameters.

**Reading history refs.** A receipt lists only the history messages that are new or changed since the agent's previous receipt, so a message identical to one sent earlier isn't listed again and messages that only moved aren't relisted. `hone context show` prints each receipt's history as `history: 5 messages (2 new listed), root e09db7e7317a`: the number of non-system messages in the request, how many of them are listed, and the first 12 hex digits of `history_root`. The root is the SHA-256 of the newline-joined hashes of those messages, in request order; `--json` gives it in full. It is for tools that hold the transcript to verify against, not something to check by hand.


## Environment variables

<details open>
<summary><b>Providers and models</b></summary>

| Variable | Purpose |
|---|---|
| `ANTHROPIC_API_KEY` | Anthropic API key, for `hone` and for `honed`'s Anthropic models |
| `OPENAI_API_KEY` | OpenAI key, or the token for an OpenAI-compatible endpoint |
| `HONE_OPENAI_BASE_URL` | OpenAI-compatible endpoint URL (DeepSeek, Qwen, Kimi, OpenRouter, vLLM, ...) |
| `HONE_OPENAI_MODEL` | Model name for that endpoint (default `gpt-4o`) |
| `HONE_CLAUDE_PERMISSION_MODE` | Permission mode passed to the `claude` CLI (default `acceptEdits`) |
| `HONE_CACHE` | Any value wraps the provider in an in-process LRU response cache (100 entries) |
| `HONE_CONTEXT_WINDOW` | Override the model's context window in tokens (4096–10000000), e.g. `32768` for a model served with a 32k window. Applies to every agent and model in the process. Hone compacts conversation history at its per-model budget ratio of this value (Qwen: 45%); the system prompt and tool schemas come on top, so windows below about 16k may still overflow. Unset: the window is inferred from the model name. Claude 4.6 and later have 1M tokens, so Hone keeps up to 600K tokens of history (60%); Opus 4.5, Sonnet 4.5 and Haiku 4.5 have 200K (120K of history). Claude Haiku 5.5 is held to 60K, so its prompts stay under its 100K-token price tier; a `[context] budget_ratio` in your user file lifts that cap, and this variable doesn't. When a session uses several models (`/model`, routing tiers), each request is fitted to the model that serves it and the history is kept for the others; with `fallback_models`, the history in every request also fits 60% of the smallest fallback's window (the system prompt and tool schemas come on top). An invalid value is ignored and logged at warn level. |

</details>

<details>
<summary><b>Context, memory and storage</b></summary>

| Variable | Purpose |
|---|---|
| `HONE_NO_INJECTION` | `1` disables proactive context injection (same as `--no-inject`) |
| `HONE_SKELETON_STRATEGY` | `adaptive` (default), `call-graph`, `hybrid`, `dependency-graph` or `flat` |
| `HONE_DISABLE_PERSISTENT_STORES` | `1` skips the memory and symbol-index stores. (`--ephemeral` does that and also skips saving the session.) |
| `HONE_MEMORY_PASSPHRASE` | Passphrase for `--encrypted-memory` (required with that flag) |
| `HONE_TOOL_CACHE` | `0` disables the tool-result cache |
| `HONE_AUDIT_LOG` | `1` writes `.hone/audit.jsonl` (same as `--audit`) |
| `HONE_WEBSEARCH_PROVIDER`, `HONE_WEBSEARCH_KEY` | `tavily`, `brave` or `exa` plus a key. Live search is not implemented yet: the `web_search` tool returns an error either way. |

</details>

<details>
<summary><b>Permissions and sandbox</b></summary>

| Variable | Purpose |
|---|---|
| `HONE_ALLOW_UNGATED_PROVIDER` | `1` lets a provider that runs its own tools be used under a non-empty permission policy (see [Permissions](#permissions)) |
| `HONE_POLICY_BUILTINS` | `1` loads the built-in permission rules and turns on pipe-to-shell denial, tool-level asks and secret redaction (opt-in; see [Built-in rules](#built-in-rules)) |
| `HONE_APPROVE` | Comma-separated permission rule ids pre-approved for `hone-mcp-server` |
| `HONE_SANDBOX_ENFORCE` | `1` turns on Landlock enforcement for shell commands on Linux (opt-in while it is validated; Seatbelt on macOS is always on) |
| `HONE_SANDBOX_EXTRA_READ` | Extra read-only roots for the shell sandbox, colon-separated |

</details>

<details>
<summary><b>Terminal UI and logging</b></summary>

| Variable | Purpose |
|---|---|
| `HONE_THEME` | `crimson` (default), `neon`, `chalk`, `minimal` |
| `NO_COLOR`, `HONE_NO_COLOR` | Disable colour (minimal ASCII theme) |
| `HONE_REDUCED_MOTION` | Disable spinner and Agent Rail animation |
| `HONE_ASCII_ONLY` | Force ASCII box drawing and file-op badges |
| `RUST_LOG` | Log filter, e.g. `warn`, `hone_core=debug` |

</details>

<a id="honed-models"></a>
**Which model `honed` runs.** At start, `honed` reads the user `~/.config/hone/config.toml`
for `default_model` and `[providers.*]`.
- **Not read:** the project file, which is untrusted, and `[[routing]]` and `fallback_models`,
  which apply to `hone` only.
- **Default:** a run with no `model` uses `default_model`. The legacy page at `/` starts on
  `server default` and sends no model unless you pick one. With none, or with a `claude-cli:`
  or `gemini-cli:` model (those run their own tools), it uses `anthropic:claude-sonnet-4-6`.
- **Model in the request:** `POST /run` and `POST /orchestrate` take `anthropic:`, `openai:`
  and `ollama:` ids; an id without a prefix is an Anthropic id. Any other id gets HTTP 400.
- **Keys:** `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, or the variable named by `api_key_env`.
  A missing key ends the run with one `error` event, for example
  `ANTHROPIC_API_KEY is not configured on this server.`
- **Ollama address:** `[providers.ollama] base_url`, default `http://localhost:11434`.
- **Messages at start:**
  - when the user file sets a model, `honed` prints it (`honed: default model … (from …)`);
  - when the default model's key isn't set, a warning names the variable it needs;
  - a user file that doesn't parse is ignored, with a warning.
- **Distributed worker:** a worker (`HONE_WORKER_COORDINATOR`) still picks its provider as before.

<a id="server-configuration"></a>

<details>
<summary><b><code>honed</code> daemon and distributed mode</b></summary>

| Variable | Purpose |
|---|---|
| `HONE_AUTH_TOKEN` | Bearer token. Required when binding a non-loopback address, whatever the role: `honed` exits 2 without it. Also needed by `hone --distributed` and by workers |
| `HONE_BIND` | Bind host, default `0.0.0.0`. Use `127.0.0.1` for loopback-only |
| `HONE_ALLOWED_HOSTS` | Comma-separated host names `honed` answers to, besides `localhost`, `*.localhost` and IP addresses, which are always allowed. `*.example.com` allows its subdomains; use a wildcard only over a domain where no one else can create names (`*.ts.net`, not `*.duckdns.org`). `*` turns the check off. Any other `Host` gets 403 `Host not allowed`. `HONE_BIND`, when it is a name, and `bore.pub`, when `bore` is installed, are added for you. A Tailscale Serve name, a LAN name or a coordinator reached by name has to be listed. An entry with a scheme, port or path stops `honed` at start (exit 2) |
| `HONE_ALLOW_UNAUTH` | Exactly `1` allows a non-loopback bind without a token (not recommended) |
| `HONE_SESSION_DB` | SQLite path for sessions (default `~/.local/share/hone/sessions.db`) |
| `HONE_EPHEMERAL` | Any value keeps sessions in memory only |
| `HONE_MEMORY_DB` | Enables `/memory` endpoints backed by this SQLite file |
| `HONE_PROVENANCE_DIR` | Records each `/run` as a hash chain here and enables `/provenance` endpoints |
| `HONE_EVAL_HISTORY_DB` | Enables `/evals` endpoints |
| `HONE_DISTRIBUTED_DB` | Run as coordinator, with the task queue in this SQLite file |
| `HONE_DISTRIBUTED_REAP_SECS`, `HONE_DISTRIBUTED_MAX_ATTEMPTS` | Lease reaper interval (default 15) and max claim attempts (default 3) |
| `HONE_WORKER_COORDINATOR` | Run as a worker that polls this coordinator URL |
| `HONE_WORKER_ID`, `HONE_WORKER_CAPABILITIES` | Worker id (default: hostname) and comma-separated tags |
| `HONE_WORKER_LSP_LANGS`, `HONE_WORKER_MCP_CONFIG`, `HONE_WORKER_MEMORY_DB` | Optional LSP languages, MCP config and memory file for the worker |
| `HONE_SHUTDOWN_GRACE_SECS` | How long the first SIGINT, SIGTERM or SIGHUP waits for running work. Whole seconds, default 20; `0` waits for nothing; an invalid value logs a warning and uses 20 |

**Shutting down `honed`.** The first SIGINT, SIGTERM or SIGHUP stops `honed` accepting connections and a worker claiming tasks. Requests and a worker task that are already running keep going, with their shell commands and MCP servers, for at most `HONE_SHUTDOWN_GRACE_SECS`; what is still running after that is dropped (a dropped worker task is requeued when its lease runs out). Then the worker's MCP servers shut down gracefully (up to 5 s, all at once), anything still running is stopped, and `honed` exits 0. A second signal during any of this stops everything at once (commands get SIGKILL, MCP servers SIGTERM and then SIGKILL after about 1 s) and ends `honed` by that signal. A signal that was ignored at start (`nohup` leaves SIGHUP ignored) stays ignored. A worker whose coordinator is the same `honed` keeps accepting connections until its task is done, so it can report its result, and then stops accepting; the one limit covers both. The limit, up to 1 s for an aborted worker, and 5 s for MCP servers fit inside a 30 s stop timeout, which is the Kubernetes default; with another grace, keep the supervisor's stop timeout above the grace plus 6 s. Docker defaults to 10 s, which is below the 20 s default grace: raise it (`docker stop --time`, `--stop-timeout`, or `stop_grace_period` in Compose) or lower `HONE_SHUTDOWN_GRACE_SECS`. systemd's default `KillMode=control-group` sends SIGTERM to every process in the unit, MCP servers and commands included, which defeats draining with tools working: use `KillMode=mixed` (SIGTERM to `honed` only, SIGKILL to the rest at the end).

</details>

## CLI flags

```text
hone [OPTIONS] [PROMPT] [COMMAND]
```

| Flag | Purpose |
|---|---|
| `PROMPT` | Run one prompt and exit (one-shot) |
| `-m, --model <ID>` | `anthropic:…`, `openai:…`, `ollama:…`, `claude-cli:…`, `gemini-cli:…` |
| `--json` | One-shot with structured JSON output (response, tool calls, usage, cost, exit status) |
| `--orchestrate` | Run the prompt through the multi-agent orchestrator |
| `--distributed <URL>` | With `--orchestrate`, dispatch subtasks through a remote `honed` coordinator (needs `HONE_AUTH_TOKEN`) |
| `--ensemble <N>` | Run N candidates (2–10) at different temperatures and rank them |
| `--recipe <NAME>`, `--list-recipes`, `--var KEY=VALUE` | Run a built-in recipe, list recipes, set recipe variables |
| `--plan <FILE>` | Execute a plan saved by plan mode |
| `--image <FILE>` | Attach png, jpg, gif or webp images to the prompt (repeatable) |
| `--session <NAME>` | Name under which a one-shot run is saved. The TUI doesn't save sessions yet; it writes a session report on exit. |
| `--ephemeral` | No memory, index or session persistence |
| `--encrypted-memory` | Encrypt memory content with AES-256-GCM (needs `HONE_MEMORY_PASSPHRASE`) |
| `--approve <RULE_ID>` | Pre-approve a permission rule's `ask` (repeatable) |
| `--audit` | Write the egress audit log to `.hone/audit.jsonl` |
| `--no-inject`, `--skeleton-strategy <S>` | Turn off context injection, or choose the skeleton strategy |
| `--no-clarify` | Don't print clarifying questions for ambiguous one-shot prompts |
| `--step` | TUI: ask before every tool call, including read-only ones. Not covered: the read-before-edit guard's own `read_file` and the automatic test run after an edit |
| `--vim` | TUI: vim-style keybindings |
| `--agent <NAME>` | Parsed but not applied yet; use `@agent-name` in the TUI |

| Subcommand | Purpose |
|---|---|
| `hone configure` | Provider wizard (writes `~/.config/hone/config.toml`) |
| `hone session list \| resume <name> \| rename <old> <new> \| delete <name>` | Named sessions |
| `hone memory ls \| show <id> \| forget --tag/--kind/--before` | Inspect and prune memory |
| `hone trace list \| show <id> \| stats` | Read the egress audit log as traces |
| `hone reports list \| show <id> \| diff <a> <b>` | Session reports |
| `hone eval <tasks.toml>` | Run an eval task file and write `report.json` / `report.md` |
| `hone spec "<goal>"` | Write requirements, design and tasks to `.hone/specs/<slug>/` |

There are no flags for temperature, iteration limit, sandbox mode or context window. Set a
budget in the TUI with `/budget <usd>`; set the context window with `HONE_CONTEXT_WINDOW`.

## Troubleshooting

<details>
<summary><b>"No AI provider detected"</b></summary>

Hone checked Anthropic, OpenAI, `claude`, `gemini` and Ollama in that order and found
none. Set a key or start Ollama:

```bash
export ANTHROPIC_API_KEY=sk-ant-...
# or
ollama pull llama3.2      # with `ollama serve` running
```

</details>

<details>
<summary><b><code>hone: config error in ...</code> and exit code 2</b></summary>

A `config.toml` failed to parse, has a key Hone doesn't know, or has an invalid value. The
message names the file and the line. Compare it with the [schema](#schema). Older docs
showed tables Hone never read, such as `[agent]`, `[http]`, `[logging]`, `[audit]`,
`[rbac]`, `[[mcp_servers]]`, `[[routing_rules]]` and `[sandbox.*]` sub-tables; they are
rejected, so delete them. Older docs also showed `[pricing.<provider>]` with
`input_per_mtok`; the real form is `[pricing."provider:model"]` with `input_per_million`
(see [Pricing and `[budget]`](#pricing-and-budget)). (`[context]` and `[memory]` are real
tables now; see [context and memory strategies](#context-and-memory-strategies).) `hone
strategies --check` reports a key Hone doesn't know without starting a model. `hone
configure` still works and rewrites the user file.

</details>

<details>
<summary><b><code>hone: warning: ... is not applied</code> or <code>... is ignored in a project config</code></b></summary>

The key is valid but Hone doesn't act on it: `[sandbox]`, `[server]` and
`daily_limit_usd` are not applied yet, a `[[routing]]` entry with an unknown `task` or a CLI
model is skipped, a routed or fallback model whose provider has no key is dropped, and a project file can't set endpoints, key
variables, the `[provider]` table or a CLI provider. The message says what to use instead.
Hone keeps running.

</details>

<details>
<summary><b><code>model '...' (from ...) needs an API key</code> and exit code 1</b></summary>

The model was chosen explicitly (`--model`, `default_model` in your user file, or the
wizard) and its provider has no key. Set the variable the message names, or pick another
model. Hone doesn't silently switch to a different provider.

</details>

<details>
<summary><b><code>hone: permission policy error: ...</code> and exit code 2</b></summary>

A `permissions.toml` failed to parse or contains an invalid rule (bad id, a host pattern
with a port, `**` inside a segment, ...). Fix the file named in the message; Hone won't run
without the rules you wrote.

</details>

<details>
<summary><b><code>requires approval (rule ...)</code> in a one-shot or <code>--json</code> run</b></summary>

Headless runs can't prompt. Re-run with `--approve <rule id>`, or change the rule.

</details>

<details>
<summary><b><code>command blocked (requires approval): ...</code></b></summary>

The shell tool's built-in checks refused a destructive, network or chained command.
There is no prompt at this layer; split the command or use a dedicated tool. See
[shell command checks](permissions-and-sandbox.md#2-shell-command-checks).

</details>

## See also

- [Getting started](getting-started.md)
- [Permissions and sandbox](permissions-and-sandbox.md)
- [Architecture](architecture.md)
- [Provider tutorial](tutorials/providers.md) (older; may be out of date, this page wins)
