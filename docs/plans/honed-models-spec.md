# `honed` runs the models the user config names: spec

Status: spec, 2026-12-21. Step A6 of `hone-apps-2026-12.md` (decision D6, gap G9).

## Problem

`honed`'s `/run` and `/orchestrate` accept only Anthropic model ids. `run_model_id` in
`crates/hone-server/src/execution.rs` turns anything else into a 400. Both handlers also build
the provider from `ANTHROPIC_API_KEY` alone.

The `hone` CLI already reads `~/.config/hone/config.toml` and builds Anthropic, OpenAI and Ollama
providers. That code lives in `bins/hone/src/main.rs` (`anthropic_provider`, `openai_provider`,
`ollama_base_url`, `build_explicit_provider`), where `honed` can't use it.

So a user whose `default_model` is an Ollama model can run turns in the terminal, but not from
the web UI, the desktop app or a phone. Neither UI sends a model, so `honed`'s default decides
every turn.

## Goal

With no model in the request, `honed` runs the user config's model through the provider the user
config describes, as `hone` does. A request may also name an `anthropic:`, `openai:` or `ollama:`
model.

## Non-goals

- **The project `config.toml`.** `honed` serves a workspace, not one repository. A project file is
  untrusted and can't choose `honed`'s model.
- **`[[routing]]` and `fallback_models`.** They stay CLI-only for now (follow-up).
- **`claude-cli:` and `gemini-cli:` models.** Those CLIs run their own tools outside Hone's
  permission checks and sandbox, so `honed` refuses them.
- **Distributed worker mode** (`HONE_WORKER_COORDINATOR` in `bins/honed/src/main.rs`) keeps its own
  provider choice (follow-up).
- **No change to the web UI or the desktop app.** Neither sends a model. The legacy page at `/`
  sent one from a fixed Anthropic list. Its first option is now `server default`, which sends
  none (review fix).

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
  CFG["~/.config/hone/config.toml<br/>default_model, [providers.*]"] --> START["honed start:<br/>ServerModels::from_user_config"]
  ENV["ANTHROPIC_API_KEY, OPENAI_API_KEY,<br/>or api_key_env"] --> START
  START --> STATE[AppState.models]
  REQ["POST /run or /orchestrate<br/>model: none, bare, or prefix:name"] --> RID[run_model_id]
  STATE --> RID
  RID -- "claude-cli:, unknown prefix, empty" --> E400[400 before any stream]
  RID --> PF[AppState::provider_for]
  PF -- "mock set (tests)" --> MOCK[mock provider]
  PF -- anthropic --> AN[AnthropicProvider<br/>key + base_url]
  PF -- openai --> OA[OpenAiProvider<br/>key + base_url]
  PF -- ollama --> OL[OllamaProvider<br/>base_url]
  PF -- "no key" --> ERR["one SSE error event:<br/>VAR is not configured on this server."]
```

## Shared construction: `hone-providers`

New module `crates/hone-providers/src/from_settings.rs`, re-exported as `hone_providers::from_settings`.
It is a new dependency of `hone-providers` on `hone-config`; `hone-config` depends only on
`hone-proto`, so there is no cycle.

- `pub const DEFAULT_OLLAMA_URL: &str = "http://localhost:11434";`
- `pub fn ollama_base_url(eff: &Effective) -> String`: `[providers.ollama] base_url`, otherwise
  `DEFAULT_OLLAMA_URL`, with trailing `/` removed.
- `pub fn anthropic_provider(eff: &Effective, key: String) -> AnthropicProvider` and
  `pub fn openai_provider(eff: &Effective, key: String) -> OpenAiProvider` use the configured
  `base_url` when there is one.
- `pub fn api_provider(model: &ModelId, eff: &Effective) -> Result<Arc<dyn ModelProvider>, ApiProviderError>`:
  - `ollama:` gives an Ollama provider at `ollama_base_url(eff)` and never needs a key.
  - `anthropic:` and `openai:` need `eff.<provider>.api_key`. Without one it returns
    `ApiProviderError::MissingKey { provider, env_var }`. `env_var` is `api_key_env` from the
    config, otherwise `ANTHROPIC_API_KEY` or `OPENAI_API_KEY`.
  - Any other prefix, or none, returns `ApiProviderError::NotAnApiModel { model }`.
  - `ApiProviderError` implements `Display` and `std::error::Error`. `MissingKey` displays as
    `"{env_var} is not configured on this server."`, the wording `/run` already uses for Anthropic.
- **The CLI uses the module.** `bins/hone/src/main.rs` drops its own three helpers and calls these
  (`build_explicit_provider`, `build_model_dispatch`, `api_provider_from_settings` and the
  default-detection path). Its behaviour and messages don't change; its existing tests guard that.

## `honed`'s model settings: `hone-server`

- `pub struct ServerModels` (in `hone_server`, re-exported at the crate root) holds:
  - `effective: Effective`;
  - `default_model: ModelId`;
  - `notes: Vec<String>`, the lines `honed` prints at start.
- `ServerModels::from_user_config(user: Option<&ConfigLayer>, env: &dyn Fn(&str) -> Option<String>) -> Result<ServerModels, ConfigError>`
  resolves the user layer only, via `hone_config::resolve::resolve(user, None, None, env)`.
  - **Default model rule:**
    - the user's model choice (`default_model`, else the `[provider]` wizard model) when its
      prefix is `anthropic`, `openai` or `ollama`;
    - otherwise `anthropic:claude-sonnet-4-6`, today's default.
  - **Notes:**
    - one note per resolver warning: `"honed: warning: {path}: {message}"`;
    - when a model choice exists: `"honed: default model {model} (from {path})"`;
    - when a choice is refused (`claude-cli:`, `gemini-cli:`):
      `"honed: warning: {path}: default_model {model} can't run in honed (it runs its own tools); using anthropic:claude-sonnet-4-6"`;
    - when the default model is `anthropic:` or `openai:` and its key resolves to nothing:
      `"honed: warning: default model {model} needs {VAR}, which isn't set in honed's environment"`,
      where VAR is `api_key_env`, else `ANTHROPIC_API_KEY` or `OPENAI_API_KEY` (review fix).
  - `ServerModels::default()` equals `from_user_config(None, env)` with the process environment.
- **`AppState`:**
  - gets `pub models: Arc<ServerModels>`, `ServerModels::default()` in every constructor, plus
    `pub fn with_models(self, models: ServerModels) -> Self`;
  - `provider_key` stays as the Anthropic key `honed` uses. `with_models` always sets it to
    `models.effective.anthropic.api_key`, so `api_key_env` is honoured even when the variable it
    names is unset (no fallback to `ANTHROPIC_API_KEY`; review fix);
    `with_provider_key` still overrides it afterwards.
- **`bins/honed/src/main.rs`:**
  - at start, builds `ServerModels::from_user_config` from the user `config.toml` and the process
    environment, prints its notes to stderr and passes it to `with_models`;
  - a config file that fails to parse or validate prints
    `"honed: warning: ignoring the user config for models: {error}"` and uses
    `ServerModels::default()`, as `honed` already does for `[pricing]`;
  - `--help` gains a line on where the model comes from (`default_model` in
    `~/.config/hone/config.toml`, `[providers.*]`, the key variables).

## Model ids in requests

`run_model_id(requested: Option<&str>, models: &ServerModels) -> Result<ModelId, (StatusCode, String)>`
replaces the current function. `/run` and `/orchestrate` both call it before any stream exists.

| Request `model` | Result |
| --- | --- |
| absent | `models.default_model` |
| `claude-opus-5-5`, no `:` | `anthropic:claude-opus-5-5` (unchanged) |
| `anthropic:x`, `openai:x`, `ollama:x` | kept, trimmed; the part after the first `:` may contain more `:` (`ollama:qwen3.8:27b`, `openai:ft:gpt-4o:org:id`) |
| `""`, `"  "`, `"ollama:"`, `"anthropic: "` | 400, empty |
| `claude-cli:x`, `gemini-cli:x` | 400, naming the prefix and saying it runs its own tools |
| any other prefix (`foo:bar`, a bare `qwen3.8:27b`) | 400, unsupported provider prefix |

Every 400 message names what is accepted: `anthropic:`, `openai:` and `ollama:` models, and that an
id without a prefix is an Anthropic id.

## Provider per request

`AppState::provider_for(&self, model: &ModelId) -> Result<Arc<dyn ModelProvider>, String>`:

- `mock_provider`, when set, wins for every model (tests).
- **`anthropic:`**: `provider_key` with `[providers.anthropic] base_url`.
- **`openai:`**: `models.effective.openai.api_key` with its `base_url`.
- **`ollama:`**: `ollama_base_url(&models.effective)`.
- A missing key is `Err("{env_var} is not configured on this server.")`.
- `/run` and `/orchestrate` keep today's shape for that case: one SSE `error` event with that
  message, then the stream closes. The Anthropic wording stays exactly
  `"ANTHROPIC_API_KEY is not configured on this server."`.
- Orchestrator workers use the run's provider and model, as now.
- A request error never shows the `base_url`'s username or password. A URL without them keeps
  today's text, so CLI messages don't change (review fix).

## Tests

1. **`hone-providers`**, unit or integration tests:
   - `ollama_base_url`: the default, a configured URL, trailing `/` removed;
   - `api_provider` for each prefix: the `ModelProvider::id()` of the result;
   - `MissingKey` with the default variable and with a custom `api_key_env`, including its `Display`;
   - `NotAnApiModel` for `claude-cli:`, `gemini-cli:` and a bare id.
2. **`hone-server` unit tests:**
   - the `run_model_id` table above, with a `ServerModels` whose default is `ollama:qwen3.8:27b`, and one with no config;
   - `ServerModels::from_user_config`:
     - an `ollama:` `default_model`;
     - a `[provider]` wizard model;
     - a `claude-cli:` `default_model` (falls back, with the warning note);
     - no file;
     - the notes' wording;
   - `with_models` filling `provider_key` from a custom `api_key_env`, and `with_provider_key` overriding it.
3. **`hone-server` integration test** (the end-to-end proof):
   - a local stub HTTP server that answers like Ollama's chat endpoint (whichever endpoint
     `OllamaProvider` calls, streamed as it expects);
   - `AppState` built `with_models` from a config whose `default_model` is `ollama:stub-model` and
     whose `[providers.ollama] base_url` is the stub;
   - `POST /run` with no `model`. The stub receives a request for `stub-model`, and the SSE stream
     carries the stub's text and ends without an `error` event.
4. **`hone-server` integration tests, failures:**
   - `POST /run` with `model: "openai:gpt-x"` and no OpenAI key gives one SSE `error` event naming
     `OPENAI_API_KEY`;
   - `model: "claude-cli:sonnet"` gives a 400 before any stream;
   - the same for `/orchestrate` (status codes only).
5. **Existing tests** that pin the old "Anthropic only" 400 for `ollama:` or `openai:` ids change to
   the new contract. Tests that pin `"ANTHROPIC_API_KEY is not configured on this server."` keep
   passing unchanged.
6. **The CLI's tests** pass unchanged.

## Docs, after the code

- `docs/tutorials/hone-on-your-phone.md`: "What you need" says `honed` runs your `default_model`, and
  an Ollama model needs no key. Start `honed` with `HONE_CONTEXT_WINDOW` when the model's server
  window is smaller than Hone assumes, as for `hone`. The "Every prompt fails" troubleshooting
  row follows.
- `docs/configuration.md`: `honed` reads the user `config.toml` for its model and providers (not
  the project file, not `[[routing]]`).
- CHANGELOG `[Unreleased]` entry, and a README "What's new" line.
