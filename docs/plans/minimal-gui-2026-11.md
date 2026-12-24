# Hone minimal GUI — plan

Written 2026-11-23. Status: draft for review, nothing built.

**2026-12-23:** item 1 and D2, sessions on three backends, are replaced by `docs/plans/phone-coding-agents-2026-12.md`, which drives Claude Code and Codex over ACP so that their approvals reach the phone.

One small desktop window, in Rust, that does four things:

1. Runs and manages sessions on three backends: Claude Code, Codex and Hone with an Ollama model.
2. Schedules agent runs.
3. Gives all three backends one shared memory, mirrored to a Google Doc.
4. Gives all three backends one browser, which you can watch.

## 0. Timing against the current gates

This plan is outside the 17 November decision. That decision stopped "web UI and desktop
features" and the shared-memory ledger, and deferred `honed` jobs until G1. G0 is due on
30 November.

Recommendation: review and settle the open decisions now (§10), start building after G0.
The dates in §7 assume the earliest start, 1 December, and move if campaign 1 needs the time.

## 1. Goal and non-goals

**Goal.** From one window, with no API keys:

- start, watch, stop and resume a session on any of the three backends;
- add a scheduled run in under a minute and see what each run did;
- read, search, add and delete shared memory, and see what was sent to Google;
- watch what an agent does in the browser, and take over when it needs you.

**Not in this plan.**

- The non-CLI audience and the six surfaces from `docs/research/gui-for-non-cli-users-2026-05.md`
  (plan canvas, connections gallery, workflow library). This window is for one technical user.
- Team features: collaboration, tunnel, distributed workers, governance.
- Installers, signing, auto-update, a launch post.
- Job heartbeat, systemd unit and the 72 h soak (P3.4, P3.5, P3.7, P3.8 of
  `trust-defaults-daemon-2026-11.md`). They stay deferred.

## 2. What exists today

Checked on `origin/main` at `fa5ee18`. The working checkout is on an older branch, so paths
below refer to main.

| Piece | State on main | Gap for this plan |
| --- | --- | --- |
| Desktop shell `apps/hone-desktop` | Tauri 2. Rust: supervisor with graceful stop, SSE runtime, tray, 30 commands. Page: plain HTML/JS, `app.js` is 1,751 lines over about ten views. `supervisor.rs`, `sse.rs` and `config.rs` do not import Tauri. | Too many views for a minimal window. None of the four views this plan needs exists in usable form. |
| Daemon turns, `POST /run` and `/orchestrate` | The provider is built from `ANTHROPIC_API_KEY` only (`hone-server/src/state.rs:114`). Without it the run returns an error (`execution.rs:379`). | With no API keys the desktop app cannot run a turn. No Ollama, Claude Code or Codex path in the daemon. |
| Daemon sessions, `/sessions` | A row is an id and a creation time (`sqlite_session.rs`). History is held by the client. | No backend, folder, title, status or transcript. Nothing to resume. |
| Provider adapters `hone-providers` | `ollama`, `anthropic`, `openai`, `claude_cli` (stream-json, `--mcp-config`, permission mode), `gemini_cli`, an ACP client. | No Codex adapter. `claude_cli` never passes `--resume`. |
| Scheduler `hone-server/src/scheduler.rs` | `ScheduleStore` in SQLite: cron expression, action (recipe or prompt), agent, last status, `due_entries`, `next_trigger_after`. | Nothing calls it. No tick loop, no routes, no CLI, no run history. |
| Memory `hone-memory` | SQLite store with FTS5 recall, kinds, tags, per-project visibility, encrypted variant. Agent tools `memory_read` and `memory_write`. `GET /memory` and `/memory/stats`, read only, when `HONE_MEMORY_DB` is set. | No write, edit or delete over HTTP. Claude Code and Codex cannot reach it. |
| MCP server `hone-mcp-server` | stdio server with the permission policy on every call. Registers five read-only tools: read, glob, grep, git status, git diff. | No memory tools, no browser tools. |
| Browser | None. Only `web_fetch`, `web_search` and a screen-capture tool. | All of it. |
| Google | None. | All of it. |

Checked against Claude Code 2.1.330, codex-cli 0.142.5 and the Ollama client (the Ollama server
runs on a separate GPU server). Flags this plan relies on, read from each tool's `--help`:

- Claude Code: `--print`, `--output-format stream-json`, `--input-format stream-json`,
  `--resume <id>`, `--fork-session`, `--permission-mode`, `--mcp-config`.
- Codex: `codex exec --json`, `codex exec resume <id>`, `-C <dir>`, `-m`, `-s <sandbox>`,
  `-c key=value`, `codex mcp`. `codex app-server` exists and is marked experimental.

## 3. Decisions

Each has a recommendation. D1 and D4 need your answer before the spec is written.

### D1. GUI toolkit

| Option | What it is | For | Against |
| --- | --- | --- | --- |
| **A. Keep the Tauri 2 shell, write a new small page** (recommended) | Rust core as today. A new plain HTML/JS page with four views replaces `dist/`. No Node, no framework. | Least work. Supervisor, tray and graceful stop are built and were checked on the real app (PRs #99, #100). A web view renders streaming Markdown, code and diffs well. | About 1,000 to 1,500 lines of JavaScript remain, so it is not all Rust. |
| B. Tauri 2 shell, page in Rust compiled to WASM (Leptos) | Same shell. View code in Rust. | All Rust. | Adds the WASM toolchain and `trunk`. Leptos is at 0.9.0-rc1. Slower edit-and-reload. |
| C. Native window with egui (`eframe` 0.37) | One Rust binary that talks to `honed`. No web view. | All Rust. One binary. UI tests run under `cargo test`. | Tray, notifications and the stop sequence must be rebuilt and re-checked. Long streaming transcripts with selectable text are weaker in egui. |

Under option A, the rule is that every decision and all state live in Rust (`honed` and
`hone_desktop_core`). The page only draws events and sends commands. That keeps the
JavaScript small and makes a later move to B or C a view rewrite, nothing more.

Stay on Tauri 2. Tauri 3 is at alpha 6.

### D2. A session belongs to its harness

Claude Code and Codex run their own tools and keep their own transcripts. Treating them as
model providers inside Hone's loop loses their session ids, so nothing can be resumed.

Recommendation: `honed` gets a session manager with one small trait and three backends.

| Backend | Starts a turn with | Resumes with | Approvals without a terminal |
| --- | --- | --- | --- |
| Claude Code | `claude -p --output-format stream-json --input-format stream-json --permission-mode <m> --mcp-config <file>` | the same plus `--resume <native id>` | None. The session runs in the chosen permission mode. |
| Codex | `codex exec --json -C <dir> -s <sandbox> -c mcp_servers.hone=…` | `codex exec resume <native id>` | None. The session runs in the chosen sandbox mode. |
| Hone | Hone's own loop with `ollama:<model>`, reading `~/.config/hone/config.toml` | history stored by `honed` | Full step mode, as the app has today. |

- Each backend turns its output into the `hone-proto` events the desktop app already draws
  (`token`, `tool_call_start`, `tool_call_end`, `approval_required`, `done`, `error`).
- `honed` stores one row per session: backend, native session id, folder, title, status,
  permission mode, times. It also keeps the event log, so a transcript reopens after a restart.
- The app never passes a `--dangerously-…` flag. The mode is shown on every session.
- Interactive approvals for Codex need `codex app-server`, which is experimental. Later.
- The stream-json parser in `adapters/claude_cli.rs` is reused. The Codex event format is
  pinned from a recorded fixture in phase 0.

### D3. Scheduling is the deferred P3 jobs work, cut down

Do not build a second scheduler. Take P3.1, P3.2, P3.3 and P3.6 from
`trust-defaults-daemon-2026-11.md` and extend the existing `ScheduleStore`.

- A job is: name, schedule, backend, folder, prompt or recipe, permission mode, wall-clock
  limit, overlap rule (`skip`), missed-run rule (`skip` or `run once`), on or off.
- A run creates a normal session, so run history and the transcript come for free.
- Jobs never run with every approval switched off. A job on a metered provider also needs
  a spend limit.
- The Google Doc sync (D4) is an internal job on the same loop.

**Where jobs run.** On whichever daemon the app is connected to.

- On the Mac, jobs fire only while `honed` is up and the Mac is awake. The tray keeps
  `honed` alive when the window is closed.
- On the GPU server, through the existing "external daemon" profile, jobs fire around the clock.
  Claude Code and Codex must be installed and signed in on that box.

### D4. Shared memory: one store, reached over MCP, mirrored to one Google Doc

- **Source of truth:** one `hone-memory` SQLite file owned by `honed`.
- **How each backend reaches it:** Hone uses its built-in tools. Claude Code and Codex get
  `memory_search` and `memory_write` from `hone-mcp-server`. The server is added per session
  (`--mcp-config`, `-c mcp_servers.hone=…`), so your own Claude Code and Codex settings are
  not edited.
- **One owner of state:** `hone-mcp-server --daemon <url>` forwards memory and browser calls
  to `honed`. The policy check and the receipt are written in one place.

**Google Doc layout (recommended).** One doc, two sections, each with one direction, so there
is never a merge:

| Section | Written by | Read by | Rule |
| --- | --- | --- | --- |
| "My notes" | You, in Google Docs | Hone pulls it into memory, tagged `source:gdoc` | Each paragraph or bullet is one memory. Deleting it in the doc deletes it from memory on the next pull. |
| "Agent notes" | Hone pushes selected memories | You | Overwritten on every push. To correct an agent note, edit it in the Memory view. |

- **API:** Google Docs `documents.get` and `documents.batchUpdate` over `reqwest`. No
  generated Google crates.
- **Sign-in:** OAuth for a desktop app, loopback redirect with PKCE (`oauth2` 5.0). The client
  id comes from your own Google Cloud project and lives in config. The refresh token goes in
  the macOS keychain (`keyring` 4.2). Nothing secret in the repo.
- **Scope:** `drive.file`. The app creates the doc itself and can touch no other file.
- **What leaves the machine:** off by default. Only memories carrying a tag you chose are
  pushed. Secrets are removed with the existing `hone-tools` redaction. Rows from the
  encrypted store are never pushed. Every push writes a receipt line listing the memory ids.
- **Sync:** on app start, every 15 minutes, and a "Sync now" button.

To check in phase 0: Google ends refresh tokens after 7 days for a consent screen left in
"Testing". If that still holds, the consent screen must be set to "In production", which
needs no review for `drive.file`.

Optional, cheap: a one-way import of the Markdown notes in `~/.agent-state/shared/`, tagged
`source:shared-notes`, so the store has real content on day one.

### D5. Browser: a Rust crate that drives Chrome, shared by all backends

Assumption: "browser" means a browser the agents use and you can watch. It does not mean a
general web browser for you inside the window. Say so if that is wrong.

- New crate `hone-browser` on `chromiumoxide` 0.9 (Chrome DevTools Protocol on tokio). It
  starts the installed Chrome with its own profile folder, so your own cookies and sign-ins
  are not visible to the agent.
- Tools: `browser_open`, `browser_read` (page text plus numbered clickable elements),
  `browser_click`, `browser_type`, `browser_screenshot`, `browser_close`.
- Registered in Hone's tool registry and in `hone-mcp-server`. `honed` owns the one Chrome
  process, so all three backends see the same pages.
- Every call passes the permission policy. There is a domain allow-list. Page text is
  untrusted and goes through the existing injection scan. No typing into password fields.
  Downloads are off.
- In the GUI: the current address, a live picture (DevTools screencast frames), the list of
  actions, and "Open window" to show the real Chrome window so you can sign in or take over.

If the phase 0 spike shows `chromiumoxide` is a poor fit, the fallbacks are `headless_chrome`
1.0 or a thin DevTools client on `tokio-tungstenite`.

## 4. Architecture

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  subgraph APP["hone-desktop (Tauri 2)"]
    V["Page: Sessions, Schedule,<br/>Memory, Browser"]
    C["hone_desktop_core:<br/>supervisor, SSE, tray"]
    V <--> C
  end

  subgraph D["honed"]
    SM["Session manager"]
    SCH["Job scheduler"]
    MEM[("Memory store<br/>SQLite")]
    GS["Google Doc sync"]
    BR["hone-browser"]
    DB[("sessions, jobs,<br/>runs, events")]
    SCH --> SM
    SM --> DB
    SCH --> DB
    GS <--> MEM
  end

  C <-->|"HTTP + SSE"| SM
  C <--> SCH
  C <--> MEM
  C <--> BR

  SM --> CC["Claude Code CLI"]
  SM --> CX["Codex CLI"]
  SM --> HL["Hone loop"]
  HL --> OL["Ollama on a GPU server"]
  HL --> MEM
  HL --> BR

  MCP["hone-mcp-server<br/>(stdio, forwards to honed)"]
  CC --> MCP
  CX --> MCP
  MCP --> MEM
  MCP --> BR

  GS <-->|"Docs API, drive.file"| GD["Google Doc"]
  BR -->|"DevTools Protocol"| CH["Chrome, own profile"]
```

A scheduled run, end to end:

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
sequenceDiagram
  participant S as Scheduler
  participant M as Session manager
  participant B as Backend (Codex)
  participant P as hone-mcp-server
  participant R as Memory store
  participant G as GUI

  S->>S: tick, job is due, no run in progress
  S->>M: create session (job id, folder, mode, limit)
  M->>B: codex exec --json, with hone MCP server
  B->>P: memory_search("release steps")
  P->>R: recall, policy check
  R-->>B: matching notes
  B-->>M: events (tokens, tool calls)
  M-->>G: SSE, shown live if the window is open
  B->>P: memory_write("…")
  P->>R: record, receipt written
  B-->>M: done, native session id
  M->>S: run finished (status, duration)
  S-->>G: notification, next run time
```

## 5. The window

A left rail with four entries and a status line. No palette, no settings page beyond what
the four views need.

| View | Shows | Actions |
| --- | --- | --- |
| **Sessions** | A list: backend badge, folder, title, status, last activity. The selected session's transcript, streaming. | New session (backend, model for Ollama, folder, permission mode, prompt). Send. Stop. Resume. Copy the command that reopens it in a terminal (`claude --resume <id>`, `codex resume <id>`). |
| **Schedule** | A table: name, backend, schedule in words, next run, last result. Run history for the selected job. | Add or edit with presets (hourly, daily, weekdays) and a cron field. Run now. Pause. Open a run as a session. |
| **Memory** | Search box and list, each entry with its source (which backend, Google Doc, typed by you). A Google Doc panel: connected or not, link, last sync, which tags are shared. | Add, edit, delete. Connect Google. Sync now. Choose shared tags. |
| **Browser** | Address, live picture, list of actions with the session that made them. | Open window. Stop. Edit the domain allow-list. |

The status line shows the daemon (local or the GPU server), which backends are usable (CLI found,
version supported, Ollama reachable) and the next scheduled run.

The old views (evals, provenance, MCP marketplace, sandbox, recipes) leave the page. Their
Rust commands stay, so nothing is lost and they can return behind an "Advanced" entry.

## 6. Requirements

Short form. Each row becomes one or more spec rows with tests in phase 0.

| Id | Requirement |
| --- | --- |
| S1 | `honed` runs a Hone turn on an `ollama:` model from `config.toml` with no API key set. |
| S2 | `POST /v1/sessions` creates a session for backend `claude-code`, `codex` or `hone`; the row stores backend, folder, mode, title, status. |
| S3 | `POST /v1/sessions/{id}/turns` streams normalised events over SSE; the same events are stored and returned by `GET /v1/sessions/{id}/events`. |
| S4 | A second turn on a Claude Code or Codex session resumes the native session id. |
| S5 | `POST /v1/sessions/{id}/stop` ends the child process group with the SIGTERM-then-SIGKILL sequence `honed` already uses. No child survives a daemon stop. |
| S6 | A missing CLI or an unsupported CLI version marks the backend unavailable with a reason. It never fails silently. |
| S7 | No backend is ever started with a flag that turns off approvals and the sandbox together. |
| J1 | Jobs and job runs persist in SQLite; `ScheduleStore` is extended, not replaced. |
| J2 | A tick loop fires due jobs, applies `overlap = skip` and the missed-run rule, and survives a daemon restart. |
| J3 | `POST/GET/PATCH/DELETE /v1/jobs`, `POST /v1/jobs/{id}/run`, `GET /v1/jobs/{id}/runs`. CLI: `hone jobs add/ls/rm/run`. |
| J4 | A run ends at its wall-clock limit and is recorded as timed out. |
| M1 | `POST/PATCH/DELETE /v1/memory` beside the existing list; every write records its source. |
| M2 | `hone-mcp-server` offers `memory_search` and `memory_write`, forwarded to `honed`, under the permission policy. |
| M3 | Claude Code and Codex sessions started by `honed` get the Hone MCP server without any change to the user's own config files. |
| M4 | Google sign-in with loopback and PKCE; refresh token only in the OS keychain. |
| M5 | Pull turns "My notes" into memories tagged `source:gdoc` and removes ones deleted in the doc. |
| M6 | Push writes only memories with a shared tag, after redaction, never encrypted rows, and records a receipt with the ids. |
| M7 | With Google not connected, nothing in the app makes a request to Google. |
| B1 | `hone-browser` starts Chrome with its own profile and stops it with the daemon. |
| B2 | The six browser tools work from Hone, and from Claude Code and Codex through MCP. |
| B3 | A navigation outside the allow-list is refused with the rule named. Page text passes the injection scan before a model sees it. |
| B4 | The GUI shows a live picture and the action list; "Open window" shows the same Chrome instance. |
| U1 | The page holds no state that is not rebuilt from `honed` on reload. |
| U2 | The window shows its first view before the daemon answers (kept from PR #100). |

## 7. Phases

Every phase follows the repo's usual pipeline: spec rows, then `test-architect` writes failing
tests, then `rust-expert` makes them pass without touching them, then `code-reviewer`. One PR
per phase, or two where noted.

| Phase | Content | Requirements | Days |
| --- | --- | --- | --- |
| 0. Spec and spikes | Write `docs/plans/minimal-gui-spec.md`. Record a `codex exec --json` fixture and a Claude Code resume fixture. Spike `chromiumoxide` against installed Chrome. Spike Google sign-in and check the token lifetime. | — | 3 |
| 1. Sessions in the daemon | Config-driven provider in `honed`; session manager; three backends; event store; stop. Two PRs: Hone backend first, then the two CLI backends. | S1–S7 | 6 |
| 2. New page, Sessions view | Replace `dist/` with the four-entry rail; Sessions view; status line. Hand check on the real app with a temporary HOME and a fresh bundle id. | U1, U2 | 5 |
| 3. Jobs and Schedule view | Extend the store; tick loop; API and CLI; Schedule view; notifications. | J1–J4 | 5 |
| 4. Shared memory over MCP | Memory write API; MCP tools; per-session MCP wiring; Memory view without Google. | M1–M3 | 4 |
| 5. Google Doc sync | Sign-in; pull; push with redaction and receipts; Google panel. | M4–M7 | 4 |
| 6. Browser | `hone-browser`; tools; MCP forwarding; policy and scan; Browser view. Two PRs: crate and tools, then the view. | B1–B4 | 6 |
| 7. Wrap-up | Full hand check of all four views; desktop README; one "What's new" line. | — | 2 |

About 35 working days. The estimate is rough; phase 0 will tighten it.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
gantt
  title Minimal GUI, earliest dates (start after G0)
  dateFormat YYYY-MM-DD
  axisFormat %d %b
  excludes weekends

  section Campaign 1 (has priority)
  G0                         :milestone, g0, 2026-11-30, 0d
  Suite A due                :milestone, sa, 2026-12-14, 0d
  Publish                    :milestone, pub, 2026-12-21, 0d

  section Foundation
  0 Spec and spikes          :p0, 2026-12-01, 3d
  1 Sessions in the daemon   :p1, after p0, 6d
  2 New page, Sessions view  :p2, after p1, 5d

  section Scheduling
  3 Jobs and Schedule view   :p3, after p2, 5d

  section Memory
  4 Shared memory over MCP   :p4, after p3, 4d
  5 Google Doc sync          :p5, after p4, 4d

  section Browser
  6 Browser crate and view   :p6, after p5, 6d
  7 Wrap-up                  :p7, after p6, 2d
```

**Cut line.** Phases 0 to 2 alone give a usable window: three backends, one session list,
no API keys. Phase 3 adds the scheduling. Each later phase is useful by itself and can be
dropped or reordered. The browser is last because it is the largest and carries the most risk.

Phases 4 and 6 touch different files from phase 3, so they can run in parallel once phase 1
is merged, if you want it sooner.

## 8. Checks before any phase is called done

- `cargo test` for every touched crate, then `cargo test --workspace`.
- `cargo clippy` with `-D warnings` on touched crates; `cargo fmt --check`.
- GUI phases: launch the real binary with a temporary HOME, exercise the view, quit with
  Cmd+Q, and confirm no `honed`, CLI, MCP server or Chrome process is left.
- Backend phases: one real turn per backend on this Mac (Claude Code, Codex, Ollama on
  the GPU server), recorded in the PR.
- Google phase: one real pull and one real push against a throwaway doc, and a run with
  Google disconnected showing no request leaves the machine.

## 9. Risks

| Risk | Handling |
| --- | --- |
| Claude Code or Codex changes its output format | Fixtures recorded at the versions seen (2.1.330, 0.142.5); a version check at start; an unknown version marks the backend unavailable (S6). |
| No approvals for Claude Code and Codex when run without a terminal | Run them in their restrictive modes and show the mode. Revisit `codex app-server` when it is stable. |
| Scheduled runs spend the same subscription limits as your own use | Wall-clock limit per job, `overlap = skip`, a visible count of runs per day. Check each provider's terms for unattended use before turning jobs on. |
| Memory sent to Google by mistake | Off by default, tag-gated, redacted, encrypted rows excluded, receipts, and M7 as a test. |
| A web page tells the agent what to do | Own Chrome profile, allow-list, injection scan, no password typing, every action listed in the Browser view. |
| The Mac sleeps and jobs are missed | Missed-run rule per job, or run the daemon on the GPU server. |
| The work pushes campaign 1 back | Start after G0; campaign dates win any conflict. |

## 10. Open questions

1. **D1:** keep the Tauri shell with a small plain page (recommended), or all-Rust view code
   with egui or Leptos?
2. **D3:** should jobs run on the Mac, on the GPU server, or both?
3. **D4:** is the two-section Google Doc right, or do you want agent notes editable in the doc?
4. **D5:** is "browser" a browser for the agents (assumed), or one for you inside the window?
5. **Timing:** start after G0 (recommended), or now?
