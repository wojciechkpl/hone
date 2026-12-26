# Debug output hides secrets

Status: implemented, 2026-12-25 (two review rounds; round 1 added the last two rules).

## Problem

Nine types derive `Debug` and print a secret in full:

| # | Crate | Type | Field | Holds |
|---|---|---|---|---|
| 1 | hone-config | `resolve::ProviderSettings` | `api_key: Option<String>` | Anthropic / OpenAI key |
| 2 | hone-config | `types::WizardProviderConfig` | `api_key: Option<String>` | key `hone configure` saved |
| 3 | hone-config | `types::ServerConfig` | `auth_token: Option<String>` | honed bearer token |
| 4 | hone-config | `mcp::McpServerConfig` | `env: HashMap<String, String>` (values) | MCP server tokens |
| 5 | hone-server | `tunnel::TunnelConfig` | `auth_token: String` | honed bearer token |
| 6 | honed | `AuthGateOk` (private) | `normalized_token: Option<String>` | honed bearer token |
| 7 | hone-desktop | `config::DaemonMode::External` | `token: Option<String>` | honed bearer token |
| 8 | hone-desktop | `commands::ExternalDaemon` (`pub(crate)`) | `token: Option<String>` | honed bearer token |
| 9 | hone-desktop | `supervisor::SidecarInfo` | `bearer_token: Option<String>` | honed bearer token |

Types that contain them and derive `Debug` print the secret too: `Effective`,
hone-server's `ServerModels`, the parsed config file types, `McpConfig`,
`DaemonProfile`, `DesktopConfig`.

Nothing prints these today (no `{:?}` of them outside tests, checked 2026-12-25).
Any one of the following would write the secret to a terminal, a log file or CI
output: a `tracing::debug!(?eff, ...)`, a `dbg!`, an `.expect()` on a `Result` that
holds one, or a failed `assert_eq!`.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
    SM[ServerModels] --> EF[Effective] --> PS["ProviderSettings.api_key"]
    CF[config file types] --> WP["WizardProviderConfig.api_key"]
    CF --> SC["ServerConfig.auth_token"]
    MC[McpConfig] --> MS["McpServerConfig.env values"]
    DC[DesktopConfig] --> DP[DaemonProfile] --> DM["DaemonMode::External.token"]
    TC["TunnelConfig.auth_token"]
    AG["AuthGateOk.normalized_token"]
    ED["ExternalDaemon.token"]
    SI["SidecarInfo.bearer_token"]
```

## Rule

- A secret prints as `<redacted>`:
  - `Some(secret)` prints as `Some(<redacted>)`, and `None` prints as `None`;
  - a `String` secret prints as `<redacted>`, even when empty;
  - MCP `env` keeps the variable names and hides every value, for example
    `env: {"GITHUB_TOKEN": <redacted>}`.
- Everything else prints as before: the same type name, field names, field order
  and values.
- The rule holds for `{:?}` and `{:#?}`.
- The containers keep `#[derive(Debug)]`. They're fixed because the types inside them are.
- Unchanged:
  - `Serialize` and `Deserialize`, so config files, `hone configure` output and API
    bodies keep the real value;
  - `PartialEq` still compares the real value;
  - `Clone`, field types and field visibility, so no call site changes.
- hone-desktop doesn't depend on hone-config, so it gets its own small helper.
- Each hand-written `Debug` destructures `self` without `..` (an enum: an exhaustive
  `match` with no `..`), so adding a field breaks the build until someone decides
  whether the new field is secret.
- An MCP file that fails to parse is logged with its path, line, column and the error
  kind only. serde_json's message quotes the offending value, so a token written as
  `"env": "GITHUB_TOKEN=..."` used to reach the `failed to parse MCP config` warning.

## Tests

- **Per type:** build the value with a known secret (for example
  `sk-test-SECRET-1234`). Check that `{:?}` and `{:#?}` don't contain it, that `{:?}`
  contains `<redacted>`, and that the other fields' values still appear (for example
  `api_key_env`, `base_url`, `url`, `port`).
- **`None`:** check that it still prints as `None` for that field.
- **Containers:**
  - `Effective` from `resolve` with `ANTHROPIC_API_KEY` set in the env function;
  - `ServerModels::from_user_config`;
  - the user config parsed from TOML with `[provider] api_key` and `[server] auth_token`;
  - `McpConfig` parsed from JSON with `env`;
  - a `DesktopConfig` with an external profile.
- **Equality and serialization still use the real value:**
  - two `ProviderSettings` that differ only in `api_key` are not equal;
  - serializing `WizardProviderConfig`, `McpServerConfig` and `TunnelConfig` still
    writes the real secret.
- **MCP parse error:** a `.hone/mcp.json` whose `env` is a string holding a secret,
  and another whose `args` is one; the captured warning names the file and the line
  but not the secret.
- **Where the tests go:**
  - `crates/hone-config/tests/debug_redact.rs`;
  - `crates/hone-config/tests/mcp_parse_log.rs` for the MCP parse error;
  - `crates/hone-server/tests/debug_redact.rs`;
  - `apps/hone-desktop/src-tauri/tests/debug_redact.rs` for its public types;
  - the private types (6 and 8) only in their file's existing `#[cfg(test)]` module.

## Out of scope

- MCP `args`: a token passed as a command-line argument stays visible in Debug.
- Zeroizing memory, or a `secrecy`-style wrapper type that would change field types.
- What still carries the real value, by design: `Serialize` sends honed tokens to the
  desktop webview (`list_daemons`) and to API bodies, including `TunnelConfig`'s JSON.
- Credentials inside a URL (`http://user:pass@host` in `base_url` or a daemon `url`)
  stay visible in Debug.
- `Config::from_toml_str`, `Config::load` and `Config::load_from_str` put toml's message, which quotes the
  source line, into their error. Only tests call them; the runtime loader
  (`ConfigLayer::from_toml`) already leaves the file's text out. Follow-up.
- Types that don't derive `Debug` today and must not start to: `AnthropicProvider`,
  `OpenAiProvider`, `QueueClient`, `SearchBackend` and hone-server's `AppState`.
