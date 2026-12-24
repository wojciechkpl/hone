# `hone acp`: run Hone from ACP clients

Status: plan, 2026-12-19. All seven decisions taken as recommended (section 8), 2026-12-19. P0 in progress; P1–P7 from 2 Feb.
Related: `docs/research/t3code-comparison-2026-12.md` (why), `crates/hone-acp-server` (what exists), `docs/acp-tool-dispatch-plan.md` (the separate ACP *client* work, out of scope here).

## 1. Goal

Add a `hone acp` subcommand that speaks the Agent Client Protocol (ACP) v1 over stdio and runs Hone's own agent loop: its tools, policy, guards, sandbox, receipts and any configured model.

Then any ACP client can run Hone:

- **T3 Code**: Settings → Providers → Local ACP command, executable `hone`, argument `acp`. That puts Hone in T3 Code's desktop, web, iOS and Android apps.
- **Zed** and other editors that host ACP agents.

**Done means:** a T3 Code thread and a Zed agent panel can each run a Hone turn on a local model. Each shows streamed text, tool calls and permission prompts, stops within a few seconds when the user presses stop, and leaves a session with receipts in Hone's store.

**Not in scope:**

- ACP v2 (preview).
- Listing in the ACP Registry (D5).
- Using the client's file system or terminals (`fs/*`, `terminal/*`); Hone keeps its own tools.
- Subagent updates.
- Hone's non-standard `tools` and `session/toolResult` extensions in the ACP client.

## 2. What exists today

`crates/hone-acp-server`, about 1,200 lines, is a workspace member that no binary uses.

| Piece | State | Gap against ACP v1 |
|---|---|---|
| `initialize` | Answers `protocolVersion: 1`, agent info | No `agentCapabilities`, no `authMethods` |
| `session/new` | Makes a UUID v7 session id, stores `cwd` | Ignores `mcpServers`, which is a required field |
| `session/prompt` | Calls `AcpHandler::handle_prompt`, streams `session/update` | Prompt blocks must carry `text`, so `resource_link` fails to parse (agents must accept it). Expects a non-standard `tools` field. Stop reason is a free string (`"error"` isn't a valid value) |
| `session/update` | `agent_message_chunk`, `tool_call`, `tool_call_update` (status only) | No content, locations, diffs, plan, usage, mode or config updates |
| `session/cancel` | Missing | It's a notification without an `id`. The stdio loop parses every line as a request, so it answers with a parse error carrying `id: null` |
| Requests to the client (`session/request_permission`) | Missing | The stdio loop can't send a request or route the client's reply back |
| Handler | Only `MockHandler` | No handler runs Hone |

On the Hone side:

| Need | Where it is | Note |
|---|---|---|
| Agent setup | Inline in `main()` of `bins/hone/src/main.rs` (lines 2859–3305) | `build_agent_config_at` (line 1110) already takes a working folder and policy; `hone eval` uses it |
| Run a turn | `AgentHandle::run_turn` / `run_turn_content` (`hone-core/src/agent.rs` 4802, 4824) | Events on an mpsc channel (`AgentEvent`, `hone-proto/src/event.rs` 109) |
| Approvals | `StepAction` on a step channel; `AgentHandle::set_step_channel` (PR #78) | With no step channel, policy `Ask` fails closed (`agent.rs` 436) |
| Cancel | Dropping the event receiver gives `AgentError::Cancelled`; the TUI then answers paused calls with `Deny` (`drain_after_cancel`, main.rs 3584) | Shell children run in their own process group and are killed when their future drops |
| Modes | `AgentMode {Build, Plan, AutoApprove}` (`plan_mode.rs`) | AutoApprove skips the pause, never the policy |
| Model switch | `check_model_switch` + `AgentHandle::set_model` | Deferred while a turn runs |
| Sessions and receipts | SQLite `cli_sessions` and `context_receipts` (`bins/hone/src/session.rs`), keyed by name | Only the one-shot and `--plan` paths save them |
| Working folder | `std::env::current_dir()` in 13 non-test places (10 in main.rs, plus settings.rs, `caching_tool.rs`, `context_injector.rs`) and relative `.hone/...` paths | One process can't serve two folders yet |
| MCP | stdio only (`McpServerConfig`) | ACP's stdio servers fit. HTTP servers need a client Hone lacks |

**Existing security bug, also in the CLI.** `McpConfig::load` merges `.hone/mcp.json` from the working folder with no trust check, and the project entry wins a name clash (`hone-config/src/mcp.rs` 52; loaded at main.rs 3166). Running `hone` in a cloned repo starts whatever servers that repo lists. In ACP mode the client chooses the folder, so this gets worse. P0 fixes it first.

## 3. Design

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TB
  C["ACP client<br/>T3 Code, Zed"] <-->|"JSON-RPC over stdio"| SDK["agent-client-protocol SDK<br/>transport, types, request routing"]
  subgraph crate["crate hone-acp-server (no Hone binary code)"]
    A["HoneAcpAgent<br/>session table, one turn per session"]
    MAP["Mapping<br/>AgentEvent → session/update<br/>permission outcome → StepAction<br/>AgentError → stopReason"]
  end
  subgraph bin["bins/hone"]
    F["SessionFactory impl<br/>builds an agent for a folder"]
    P["Per-folder bundle<br/>settings, policy, HONE.md, index, memory"]
  end
  SDK <--> A
  A --> MAP
  A -->|"new session(cwd, mcpServers)"| F
  F --> P
  F --> H["AgentHandle<br/>tools, policy, guards, sandbox, MCP"]
  A <-->|"run_turn, events, step channel"| H
  H --> R[("sessions.db<br/>receipts")]
```

### 3.1 Protocol layer: the official SDK (D1)

Replace the hand-rolled JSON-RPC in `hone-acp-server` with the `agent-client-protocol` crate:

- Version 5.9.0 (2026-12-11), Apache-2.0.
- MSRV 1.88 and edition 2024, the same as Hone.
- Implements the agent side over stdio, including sending requests to the client and receiving its replies.

Pin the exact version, keep the `unstable_*` features off, and update it on purpose rather than by range: it moved from 5.7 to 5.9 in one week.

The crate keeps its name but changes role. It holds the session table and the mapping, which are pure and testable without the binary. It defines a `SessionFactory` trait that `bins/hone` implements, because the agent setup and the session store live in the binary. The duplicated wire types and the hand-rolled transport go away.

### 3.2 Setup and sessions

**`initialize`**

- Echo `protocolVersion: 1`.
- Advertise only what Hone does: `promptCapabilities.image: true` (Hone takes images through `run_turn_content`) and `embeddedContext: true`. Advertise `loadSession` and `sessionCapabilities.list` only after P6 lands. Leave `mcpCapabilities.http` off.
- Send `authMethods: []`. Hone reads keys from its own config and environment, and T3 Code passes environment variables per provider instance.

**`session/new(cwd, mcpServers)`**

- Check that `cwd` is absolute and exists.
- Build the session through `SessionFactory::new_session(cwd, servers)`. That loads the folder's settings, policy, HONE.md and persistence bundle (section 3.6), and starts the MCP servers.
- MCP servers from the client count as trusted: the user configured them in the client. Project MCP files follow the P0 rule.
- Return the session id and `configOptions` (section 3.5).

**One turn per session.** A second `session/prompt` while one runs gets an error. Sessions run in parallel, each on its own `AgentHandle`.

**Stdin and stdout belong to the protocol.**

- `hone acp` reads nothing from stdin outside the protocol. The one-shot clarify step, which only prints to stderr, isn't on this path.
- It sends logs to stderr only.
- It never enters raw mode.
- A test checks that every stdout line is JSON-RPC.

**Shutdown.** When stdin reaches end of file, `hone acp` cancels every running turn, shuts the MCP servers down gracefully and kills leftover commands, using the same helpers as the CLI exit path.

### 3.3 A prompt turn

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
sequenceDiagram
  participant C as Client
  participant A as HoneAcpAgent
  participant H as AgentHandle
  participant P as Policy and guards
  C->>A: session/prompt(blocks)
  A->>H: run_turn_content(content, events)
  H-->>A: Token, ToolCallStart
  A-->>C: agent_message_chunk, tool_call
  H->>P: tool call
  alt policy Deny
    P-->>H: blocked inside Hone, nothing sent to the client
  else pause (approval policy) or policy Ask under D2 "client"
    H-->>A: ToolCallPaused
    A->>C: session/request_permission
    C-->>A: selected optionId, or cancelled
    A->>H: StepAction
  end
  H-->>A: ToolCallEnd, Done(usage, cost)
  A-->>C: tool_call_update, usage_update
  A-->>C: response stopReason end_turn
```

**Prompt blocks.**

- `text` passes through as is.
- `resource_link` turns into a file reference line.
- `resource` (embedded) turns into a fenced block headed by its URI.
- `image` becomes image content.
- Hone rejects other block types, as the spec allows when the capability isn't advertised.

**Event mapping.**

| Hone `AgentEvent` | ACP `session/update` |
|---|---|
| `Token{text}` | `agent_message_chunk` (text) |
| `ToolCallStart{id,name,args}` | `tool_call`: `toolCallId` = id, `title` from the tool and its main argument, `kind` from a fixed table (read, edit, execute, search, fetch, other), `status: in_progress`, `rawInput` = args, `locations` when a path argument exists |
| `ToolCallEnd{id,result,is_error}` | `tool_call_update`: `status` `completed` or `failed`, `content` = result text, cut to a size cap. Edit tools send `diff` content (`path`, `oldText`, `newText`) when the tool result carries both texts (P5) |
| `ModelInfo{context_window}` + `Done{usage,cost_usd}` | `usage_update`: `used` = input tokens of the last request, `size` = context window, `cost` = session total in USD |
| `ModelFallback{requested,fallback,reason}` | One `agent_message_chunk` line saying which model took over. The `notice` update is used instead only when the client advertises it |
| `PlanCreated` (orchestrator) | `plan` entries |
| `Error{message}` | Ends the turn with a JSON-RPC error carrying the message |
| `ContextAssembled{receipt}`, memory events | Not sent. They go to the receipt store (section 3.6) |

Hone has no thinking event, so `agent_thought_chunk` waits for one.

**Stop reasons.**

| Turn ends with | `stopReason` |
|---|---|
| `Done` | `end_turn` |
| `AgentError::Cancelled` | `cancelled` |
| `AgentError::BudgetExceeded` (the session's USD cap) | `max_turn_requests`, the nearest value: ACP has no cost-cap reason. A message line naming the cap comes first |
| `AgentError::ContextOverflow` | `max_tokens` |
| Any other error | A JSON-RPC error, not a stop reason |

### 3.4 Permissions (D2)

Hone has two kinds of prompt, and they map differently:

1. **Pauses from the approval policy** (`ToolApprovalPolicy`: risky tools, step mode). These go to the client as `session/request_permission`. Under T3 Code's Auto or Full access the client approves them, which equals Hone's AutoApprove mode. Campaign 1's headless arms also ran this way.
2. **Policy rules.**
   - **`Deny` rules** are enforced inside Hone and never sent to the client.
   - **`Ask` rules** are the open question. In campaign 1's guarded arm, Hone ran headless with no step channel, so `Ask` rules blocked. Forwarding them to a client that approves everything makes them allows. D2 decides the default. Either way, it is exposed as a session config option, "Policy prompts: block / ask me", so a user running T3 Code in Supervised mode can switch it per thread.

**Options sent with each request:**

- `allow_once` "Allow"
- `allow_always` "Always allow `<tool>` in this session"
- `reject_once` "Reject"

Hone has no "deny always", so `reject_always` isn't offered.

**Outcome mapping:**

| Client answer | `StepAction` |
|---|---|
| `allow_once` | `Proceed` |
| `allow_always` | `ApproveAlways(tool)`, kept in `SessionApprovals` |
| `reject_once` | `Deny("rejected in client")` |
| `cancelled` | `Deny`, and the turn is cancelling anyway |

**Sandbox.** Linux Landlock enforcement stays opt-in through `HONE_SANDBOX_ENFORCE=1`. The docs say how to set it in T3 Code's per-provider Environment settings. Campaign 1 measured the guarded arm on Linux with enforcement on and policy `Ask` blocking. Hone on macOS, or with `Ask` rules forwarded to an auto-approving client, is unmeasured, and the docs say so.

### 3.5 Modes and models

ACP now prefers session config options to modes, and clients still read both. So Hone sends:

- **`mode`** (select): Build, Plan, Auto-approve, mapped to `AgentMode` through the existing `set_mode`. Also sent as legacy `modes` with `current_mode_update`.
- **`model`** (select): the models Hone's config can reach (the configured provider's models and the routing tiers). `session/set_config_option` goes through `check_model_switch` and `AgentHandle::set_model`. A switch requested during a turn applies to the next turn and is reported with `config_option_update` once applied.
- **Policy prompts** (select): block / ask me (D2).

Slash commands (`available_commands_update`) wait: most of Hone's are TUI commands. Recipes could be exposed later.

### 3.6 Working folders, persistence and receipts (D3)

**Working folder.** Every session carries its own folder. The 13 `current_dir()` reads and the relative `.hone/...` paths take the session folder as a parameter instead:

- settings and policy loading
- `.hone/mcp.json`
- HONE.md
- `context_injector`
- the caching tool
- persistence

`build_agent_config_at` already covers the tools and policy. The setup in `main()` moves into a function that both the CLI and the factory call, so the CLI keeps one code path.

**Persistence.** There is one persistence bundle (code index, file watcher, memory store) per distinct folder, shared by the sessions on it and opened on first use. `HONE_DISABLE_PERSISTENT_STORES=1` works as in the CLI.

**Receipts.**

- After each turn the session is saved to `sessions.db` under the name `acp-<sessionId>`, with its context receipts, through the existing `auto_save_session` path.
- P6 adds a `cwd` column, so `session/list` can filter by folder.
- `session/load` replays the history as `user_message_chunk`, `agent_message_chunk` and `tool_call` updates, then answers.
- `session/resume` (no replay) waits.

After a T3 Code checkpoint rollback, the client starts a fresh session with the kept history. Hone records that as a new session.

## 4. Phases

Each phase is one pull request and follows the repo's TDD rule:

1. `test-architect` writes failing tests.
2. `rust-expert` makes them pass without touching the tests.
3. `code-reviewer` reviews.

Every PR must pass:

- `env -u HONE_CONTEXT_WINDOW cargo test --workspace`
- `cargo clippy --workspace -- -D warnings`
- `cargo fmt --check`

| Phase | Content | Tests that define it | Size |
|---|---|---|---|
| **P0** | Project MCP trust fix (D6): ignore `.hone/mcp.json` unless the user trusts the project; warn on stderr naming the ignored file; a project entry can never replace a user entry of the same name | Untrusted project file: no server started, warning printed. Trusted: merged. Name clash: user entry kept | S |
| **P1** | SDK transport and session table in `hone-acp-server`; `SessionFactory` trait; `HoneCmd::Acp` that answers `initialize` and `session/new`; stdout discipline | An SDK client over an in-memory duplex: initialize, new session, a second prompt rejected while one runs, cancel no longer a parse error. Binary test: every stdout line is JSON-RPC | M |
| **P2** | Setup moved out of `main()`; per-session folder; prompt turn with the event mapping and stop reasons | Golden JSON for each mapping row; a turn against a fake OpenAI-compatible server (the `TcpListener` pattern in `bins/hone/tests/base_url_v1_entry.rs`) with one tool call; two sessions in different folders read their own files and policy | M–L |
| **P3** | `session/cancel` | A turn running `sleep 30` through the shell tool: cancel gives `stopReason: cancelled` within 3 s, and the child process is gone | S |
| **P4** | Permissions and the D2 option | A paused call becomes `request_permission`, and each outcome gives the right `StepAction`. A `Deny` rule never reaches the client. An `Ask` rule blocks or prompts per the option. `allow_always` covers the next call in the same session | M |
| **P5** | Config options (mode, model, policy prompts); `usage_update`; edit diffs; model-fallback line | Set mode → `AgentMode` changes; set model mid-turn → applied next turn; usage numbers match `Done` | S–M |
| **P6** | Save sessions and receipts each turn; `session/list`, `session/load` | A session saved after a turn has receipts. List filters by folder. Load replays updates in order, then answers | M |
| **P7** | Manual checks in T3 Code (Local ACP command) and Zed on the Mac and on a Linux host; `docs/tutorials/acp.md`; README What's new line | A checklist in the PR: text, tool call, permission prompt, stop, model switch, mode switch, session list | S |
| P8 (D5) | ACP Registry listing: an auth method, `agent.json`, monochrome 16×16 `icon.svg`, release binaries for the listed platforms | Registry CI | M |

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
gantt
  title hone acp, if D0 is "P0 now, the rest after the paper"
  dateFormat YYYY-MM-DD
  axisFormat %d %b
  section Now
  P0 project MCP trust fix         :p0, 2026-12-21, 2d
  section After the paper
  P1 SDK transport + skeleton      :p1, 2027-02-02, 3d
  P2 setup refactor + prompt turn  :p2, after p1, 5d
  P3 cancel                        :p3, after p2, 1d
  P4 permissions                   :p4, after p3, 3d
  P5 options, usage, diffs         :p5, after p4, 2d
  P6 sessions + receipts           :p6, after p5, 3d
  P7 client checks + docs          :p7, after p6, 2d
```

P1 to P7 take about 19 working days of agent-paced work, plus review. P3 and P4 can swap. P5 and P6 don't depend on each other.

## 5. How it will be checked

| Level | What it shows |
|---|---|
| Crate unit tests | Mapping tables, permission outcomes, stop reasons. No model, no binary |
| SDK client over an in-memory duplex | Protocol behaviour: ordering of updates before the response, cancel, one turn per session. Uses `MockProvider` from `hone-providers/src/mock.rs` (scripted text, tool calls and usage) behind a test `SessionFactory` |
| Binary tests (`bins/hone/tests/acp_*.rs`) | The real `hone acp` with a temporary `HOME`, `HONE_DISABLE_PERSISTENT_STORES=1` and a fake OpenAI-compatible server. Stdout cleanliness, cancel killing children, two folders |
| ACP test suite (agentclientprotocol.com/libraries/testing) | If it can drive a stdio agent; not read yet |
| Manual, P7 | T3 Code and Zed, on a local Ollama model and on a cloud model |

## 6. Risks

| Risk | Effect | Answer |
|---|---|---|
| SDK churn (three minor versions in a week) | Breaking changes on update | Pin exactly; update in its own PR with the protocol tests |
| Setup refactor out of `main()` changes CLI behaviour | Regressions in the measured CLI | Move it without changing behaviour, in its own commit, with the existing binary tests green before the ACP code uses it |
| `Ask` rules auto-approved by the client | Weaker than the measured setup, unseen by the user | D2 default; the option shown in the client; docs |
| A per-folder index for every T3 Code worktree | Disk and CPU from indexing each worktree | Bundle opened lazily and shared per folder; stores can be turned off |
| Clients differ (T3 Code tries ACP v2 first; Zed's coverage of config options) | Features missing in one client | v1 only; send both legacy modes and config options; P7 checks both clients |
| Hone code that reads stdin or prints to stdout | Corrupted protocol stream | Stdout test in P1; ACP mode reads stdin only through the protocol |

## 7. Order and gates

**Moved 2026-12-23:** P1–P7 now start after P5 of `docs/plans/phone-coding-agents-2026-12.md`, around mid-April 2027 (that plan's D7). Its P1 adopts the same ACP SDK, so this plan's protocol work gets shorter.

The positioning doc (`docs/research/pmf-niche-2026-11.md`) stops web UI and desktop work until gate G1. `hone acp` is an integration rather than a UI of Hone's own, but it competes for the same time as the confirmatory campaign and the paper.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  D0{"D0: when?"} -->|"recommended"| N["P0 now<br/>(CLI security fix)"]
  N --> W["Confirmatory campaign,<br/>c2, paper"]
  W --> R["P1–P7 from 2 Feb"]
  D0 -->|"alternative"| A["P0–P7 now,<br/>alongside the campaign"]
  R --> D5{"D5: Registry?"}
  A --> D5
```

## 8. Decisions

All taken as recommended on 2026-12-19.

| # | Question | Options | Recommendation |
|---|---|---|---|
| D0 | When to build | (a) P0 now, P1–P7 after the paper; (b) everything now; (c) everything after G1 | **(a)**: P0 fixes a CLI security bug that exists today; the rest doesn't touch the measured paths until then |
| D1 | Protocol layer | (a) official `agent-client-protocol` SDK; (b) extend the hand-rolled crate | **(a)**: the crate needs a bidirectional transport anyway, and the SDK has it, with all v1 types |
| D2 | Default for policy `Ask` rules in ACP mode | (a) block, as in the measured setup, switchable per session; (b) send to the client | **(a)**: T3 Code's default Full access would approve them unseen; the option lets Supervised users opt in |
| D3 | Several working folders | (a) one process, folder passed explicitly; (b) a child process per session | **(a)**: 13 call sites, and `hone eval` already runs agents in other folders; (b) needs a second protocol between parent and child |
| D4 | Sessions in the first release | (a) save + list + load (P6); (b) save only | **(a)**: T3 Code's "List sessions" imports them, and load is what makes receipts visible later |
| D5 | ACP Registry listing | (a) later, after P7 works in daily use; (b) part of this plan | **(a)**: it needs an auth method, an icon and release binaries for six platforms |
| D6 | How a project becomes trusted for `.hone/mcp.json` | (a) list of trusted project folders in the user config; (b) ask on first use; (c) never load project MCP files | **(a)**: no prompt in headless and ACP modes; the user config is already the trusted layer |
