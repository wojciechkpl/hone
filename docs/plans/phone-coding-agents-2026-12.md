# Coding agents from your phone, with receipts: plan

*Written 2026-12-23. Status: decisions D1–D7 taken as recommended on 2026-12-23. The S1 spike starts 2027-01-05; nothing is built yet.*

Run a coding task from the phone on your own computer, with a local model, Claude Code or Codex.
Approve what the agent wants to do, and review an audit record of what it did before any of it
is kept.

## 0. Where this sits

- **Builds on** the apps plan (`docs/plans/hone-apps-2026-12.md`). Phase A gave an installable
  web UI that sends `honed`'s token. Step A6 made `honed` run the model in the user `config.toml`,
  so a local Ollama model works from the phone.
- **Reverses one earlier conclusion.** The T3 Code comparison
  (`docs/research/t3code-comparison-2026-12.md`, §4.1) said not to build more Hone interface,
  because T3 Code already ships phone apps that drive many agents. This plan builds one anyway,
  but narrowly: only the parts T3 Code and the others lack (section 3). Everything a session
  produces stays usable from T3 Code later through the `hone acp` plan.
- **Overrides a stop.** The positioning doc (`docs/research/pmf-niche-2026-11.md`) stopped web UI
  and desktop work until gate G1. This became the focus on 2026-12-23, with campaigns still
  taking priority when one runs (D7).
- **Replaces** the minimal GUI plan's session manager (`docs/plans/minimal-gui-2026-11.md`, D2).
  That plan drove Claude Code and Codex through their headless CLIs, which can't ask for
  approval. This plan drives them through ACP instead (D3).

## 1. Goal and non-goals

**Goal:** a developer installs Hone on a computer, pairs a phone by scanning a QR code, and
within 15 minutes has started a task, approved a command and reviewed the result. They can do
this with a local model, Claude Code or Codex, and switch between them per task.

**Non-goals for this plan:**
- an editor, a terminal or a file browser on the phone;
- agents running in the cloud: every task runs on the user's own computer;
- App Store and Google Play listings (D2, D6);
- general assistant work such as email or calendar (the Duet-style idea, set aside on 2026-12-23);
- a relay service; Tailscale carries the traffic (D2).

## 2. What exists today

**Outside Hone** (as of 2026-12-23):

| What | Phone control | Agents | Local models | Audit |
| --- | --- | --- | --- | --- |
| Claude Code Remote Control | Claude app or claude.ai, QR pairing; one remote session per Claude Code instance | Claude Code only | No | Claude Code's own transcript |
| T3 Code | iOS, Android, web, desktop; own relay, LAN pairing, Tailscale | Claude Code, Codex, OpenCode, Pi, any ACP agent | Only through agents such as OpenCode or Pi | Event log with a bounded replay window; checkpoints as hidden git refs |
| Omnara, Remote Codetrol, Forge Remote, CodeVibe | iPhone apps (claims from their store pages, not checked) | Claude Code and Codex; some also Gemini, Copilot, Ollama | Remote Codetrol lists Ollama | Not stated |

**ACP adapters:** the ACP Registry lists `claude-agent-acp` (Claude Code) and `codex-acp` (Codex),
both npm packages. One ACP host can therefore drive either agent the same way.

**Inside Hone:**
- **`honed`:** runs Hone's agent loop with approvals (`/run/{id}/step`), sessions, rate limit and
  token. Since A6 it runs Anthropic, OpenAI-compatible or Ollama models from the user config.
- **Web UI:** installable on iPhone and Android over Tailscale Serve, sends the token, and runs
  under a CSP.
- **ACP crates:** an ACP client (`crates/hone-providers/src/acp/`, tool dispatch complete) and an
  ACP server crate (`crates/hone-acp-server`) that no binary uses yet.
- **`hone-provenance`:** a tamper-evident SHA-256 hash chain over run events.
- **`hone configure`:** a wizard that picks a provider, Ollama included, and writes `config.toml`.
  It doesn't download a model, set the context length or test tool calls.
- **Schedule store:** `crates/hone-server/src/scheduler.rs`, not wired. Not needed here.

## 3. Where Hone can be different

Phone control alone is crowded; Anthropic ships it for Claude Code, and T3 Code for many agents.
Three things are not covered:

1. **One audit record for every agent.** It shows what was asked, what the agent did, what changed,
   who approved what from which phone, and what it cost, in one format and in a tamper-evident
   chain, whether the work was done by Claude Code, Codex or a local model.
2. **Local models that work on the first try.** Setup downloads a model that was measured to
   work with Hone's tools on that much memory. It also sets the context length and proves a
   tool call works before the first task.
3. **Safe by default.** New tasks ask before commands, never start with full access, and each
   task works in its own git worktree. T3 Code's default for new threads is full access.

## 4. The loop the user sees

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  P["Pair once<br/>scan QR on the computer"] --> N["New task<br/>repo, agent, what to do"]
  N --> W["Watch<br/>live progress"]
  W --> A{"Needs you?"}
  A -- "push notification" --> AP["Approve or deny<br/>plain-words card"]
  AP --> W
  A -- "done" --> R["Review the receipt<br/>diff, commands, tests, cost, approvals"]
  R --> S["Keep: commit on a branch,<br/>optional pull request"]
  R --> D["Discard"]
  R --> C["Continue, or retry<br/>with another agent"]
  C --> W
```

**Screens:**
- **Tasks:** grouped as *Needs you*, *Running*, *Ready to review* and *Done*. Each row shows the
  repo, an agent badge (Local, Claude Code, Codex) and the time.
- **New task:**
  - a repo from the folders `honed` is allowed to use;
  - an agent, greyed out with the reason when it isn't installed or signed in;
  - the request, typed or dictated with the phone keyboard;
  - the mode: *Ask* (default) or *Auto-edit*.
- **Approval card:** the command or edit in plain words, with a diff preview for edits. Buttons:
  *Approve*, *Deny*, *Allow for this task*.
- **Receipt:** see 5.3. Buttons: *Keep*, *Open pull request*, *Discard*, *Continue*,
  *Retry with another agent*.
- **Settings:** paired devices (with *Revoke*), agents and their status, and the model in use.

## 5. Design

### 5.1 Topology

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TB
  PH["Phone<br/>installed web app"] -- "HTTPS, Tailscale Serve<br/>per-device token" --> HD
  PUSH["Apple / Google push"] -. "Web Push" .-> PH
  subgraph PC["Your computer"]
    HD["honed<br/>task manager, audit chain, pairing"]
    HD -- "in process" --> HL["Hone loop"]
    HD -- "ACP over stdio" --> CC["claude-agent-acp<br/>→ Claude Code"]
    HD -- "ACP over stdio" --> CX["codex-acp<br/>→ Codex"]
    WT["git worktree per task"]
    HL & CC & CX --> WT
  end
  HD -. "notify" .-> PUSH
  HL --> OL["Ollama, this computer<br/>or another on the network"]
  CC --> AN["Claude subscription or key<br/>(user's own sign-in)"]
  CX --> OA["ChatGPT subscription or key<br/>(user's own sign-in)"]
```

- **The task manager** in `honed` owns each task: its agent, worktree, status, ACP session id,
  events and audit chain. It's stored in SQLite next to the sessions database, so tasks survive
  a restart.
- **Claude Code and Codex** run as ACP agents. The user installs the adapters and signs in to
  each CLI; Hone never handles those credentials and doesn't bundle the adapters.
- **The Hone loop** stays in process, as today, and writes the same task events. `hone acp`
  isn't needed for this plan.

### 5.2 A task, start to finish

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
sequenceDiagram
  participant P as Phone
  participant H as honed
  participant G as git
  participant A as Agent (ACP)
  P->>H: POST /tasks (repo, agent, request, mode)
  H->>G: worktree at HEAD, record start commit
  H->>A: initialize, session/new (cwd = worktree)
  H->>A: session/prompt
  A-->>H: session/update (text, tool calls)
  H-->>P: SSE events
  A->>H: session/request_permission
  H-->>P: Web Push "Codex wants to run a command"
  P->>H: approve (device id)
  H->>A: permission answer
  A-->>H: turn ends
  H->>G: checkpoint ref, diff for this turn
  H-->>P: Ready to review
  P->>H: Keep
  H->>G: commit on hone/<task>, optional pull request
```

- **Deny rules stay in `honed`.** A request the user's policy denies is answered "no" by `honed`
  and is never shown as a question. This is the same rule as the ACP plan's D2.
- **Allow for this task:** remembered for that task only, and recorded.
- **Cancel:** `session/cancel` ends the agent's turn. `honed` also stops the adapter's process
  group if it doesn't end within a few seconds.

### 5.3 The audit record

One hash chain per task (`hone-provenance`), with these entries:

| Entry | Contents | Source |
| --- | --- | --- |
| task | repo, start commit, agent and version, mode, device | observed by `honed` |
| prompt | the request, and every later message from the user | observed |
| agent message | the text, merged per turn | reported by the agent |
| tool call | kind, input, an excerpt of the output, status | reported; observed when the agent uses `honed`'s file and terminal methods (spike S1) |
| permission | the question, the answer, which device answered and when, or "denied by policy" | observed |
| checkpoint | turn number, git ref, files changed, diff hash | observed (git) |
| usage | model, tokens and cost, when the agent reports them | reported |
| outcome | kept (commit, branch, pull request), discarded, or failed | observed |

- **Receipt screen:** a summary line, the files changed with their diff, the commands with exit
  codes, the test result if a test command ran, the approvals, and tokens and cost.
- **Trust labels:** every line is marked *observed* or *reported*, so nobody mistakes an agent's
  own account for proof. The git diff is the ground truth for files. Side effects outside the
  worktree are only as visible as the agent reports them, and the receipt says so.
- **Export:** JSON and Markdown. `hone audit verify <file>` checks the chain.
- **Comparing agents:** *Retry with another agent* starts from the same start commit, so two
  receipts for the same request can be compared side by side. This ties the app back to the
  measurement work.
- **Lessons from the CLI's audit log (2026-12-24).** `honed` writes no audit log today: it
  sets `egress_log: None` in all three places. The CLI's `--audit` log (`EgressLog`,
  `.hone/audit.jsonl`) has three defects that P3 must not repeat:
  - a write that fails partway leaves the written entries queued, so the next write duplicates
    them;
  - it writes the file with blocking calls in async code while holding the lock;
  - its queue has no limit when writes keep failing.

  For P3:
  - mark an entry as written only once it is stored;
  - write off the async threads;
  - when storage fails, report it on the receipt instead of dropping entries.

### 5.4 Local model setup

`hone setup` on the computer. The same steps also appear as a page in the web UI when it's
opened on the computer itself.

1. **Where the model runs:** this computer, another machine on the network (the path in
   `docs/tutorials/local-model-remote-gpu.md`), a cloud API key, or Claude Code or Codex.
2. **Find Ollama** at `localhost:11434` or a given address. If it's missing, link to its
   installer; never install it silently.
3. **Recommend a model** for the memory found (GPU memory, or unified memory on a Mac), from a
   short list measured to call Hone's tools correctly. Campaign data feeds the list.
4. **Download it** with progress, then set the context length on both sides
   (`OLLAMA_CONTEXT_LENGTH`, `HONE_CONTEXT_WINDOW`). Getting this wrong is the most common
   failure in the local-model tutorial.
5. **Smoke test:** one prompt that must make one tool call. The result is shown in plain words.
6. **Write `config.toml`** (`default_model`, `[providers.ollama] base_url`). `honed` picks it up
   at its next start (A6).

For Claude Code and Codex, setup only checks that `claude` and `codex` are installed and
signed in, and that each adapter starts. It links to their own sign-in.

### 5.5 Pairing and devices

- **Pairing:** `honed pair`, or a button in the desktop app, shows a QR code holding the HTTPS
  address and a one-time code that is valid for 5 minutes. The phone exchanges the code for its
  own device token, which is stored only in that browser.
- **Devices:** listed in Settings with name, pairing time and last use, and each can be revoked.
  The audit record names the device that approved.
- **Admin token:** `HONE_AUTH_TOKEN` stays the admin token on the computer; phones never see it.
- **Host check:** the Host-header allowlist (follow-up G10 in the apps plan) becomes required,
  because the phone can start agents that have shell access. It is specified in
  `docs/plans/honed-host-check-spec.md`; pairing can fill in `HONE_ALLOWED_HOSTS` later.

### 5.6 Notifications

- **Web Push:** `honed` generates its own VAPID key pair and stores one subscription per device.
  Web Push works for home-screen web apps on iOS 16.4 and later, and on Android Chrome.
- **When:** an approval is needed, a task is ready to review, or a task failed.
- **Payload:** no code, paths or secrets: "Codex wants to run a command in *hone*. Tap to review."
- **If push fails:** the *Needs you* list still shows everything. A native shell (the apps plan's
  route R2) is the fallback if push proves unreliable in daily use.

## 6. Phases

| Phase | What | Rough size (one person) |
| --- | --- | --- |
| S1 | **Spike** (see the list below) | 1 week |
| P1 | **Tasks over ACP:** task manager, worktree per task, ACP host for both adapters, the Hone loop as a third backend, cancel, saved events | 3 weeks |
| P2 | **The phone loop:** tasks, new task, live view, approval cards, Web Push, QR pairing and device tokens | 3 weeks |
| P3 | **Audit:** chain per task, checkpoints and diffs, receipt screen, export, `hone audit verify`, retry with another agent | 2–3 weeks |
| P4 | **Local setup:** `hone setup` and its web page, model list from campaign data, smoke test | 2 weeks |
| P5 | **Ship:** release binaries with the web UI built in, install docs, a test with 3–5 developers, fixes | 2 weeks |

**The S1 spike** records real `claude-agent-acp` and `codex-acp` sessions from a small ACP host,
and answers:
- Do both send `session/request_permission` for commands and edits?
- Do both honour `session/cancel`, and can a session be resumed?
- Do they use the client's file and terminal methods? If they do, `honed` observes tool calls
  directly and can apply Hone's policy to them.
- Do they work with the user's own subscription sign-in, and do their terms allow use from a
  third-party client like this?
- What `session/update` kinds do they send? These are pinned as test fixtures.

If either adapter fails on permissions, D3 falls back to its headless CLI for that agent, without
approvals from the phone, and the app says so.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
gantt
  dateFormat YYYY-MM-DD
  axisFormat %d %b
  section Build
  S1 spike           :s1, 2027-01-05, 7d
  P1 tasks over ACP  :p1, after s1, 21d
  P2 phone loop      :p2, after p1, 21d
  P3 audit           :p3, after p2, 18d
  P4 local setup     :p4, after p3, 14d
  P5 ship and test   :p5, after p4, 14d
  section Other plans
  hone acp plan P1-P7 :acp, after p5, 28d
```

## 7. Checks before a phase is called done

- **Tests first**, with separate test and implementation agents, as for every Hone change.
  ACP sessions are tested against the fixtures recorded in S1, with no network.
- **P2:** checked on a real iPhone and a real Android phone: pairing, a push that arrives while
  the phone is locked, approving from the notification.
- **P3:** `hone audit verify` fails on any edited, inserted or removed entry. The receipt for a
  Codex task and a Claude Code task show the same sections.
- **P4:** on a clean machine, `hone setup` reaches a passing smoke test with no manual edits.
- **P5:** at least 3 of 5 test users go from install to a reviewed task in 15 minutes without
  help. Every point where someone got stuck is fixed or written down.

## 8. Risks

| Risk | What to do |
| --- | --- |
| Anthropic, OpenAI or T3 Code ship the same audit and local-model features | Stay narrow and ship P3 early. Keep the record format documented so other tools could read it |
| ACP adapters change fast (several versions a month in the 2026 registry snapshots) | Pin versions, record fixtures, and show the adapter version in every receipt |
| Adapter terms, or the agents' sign-in rules, don't allow this use | S1 checks before any build. Hone never bundles the adapters or handles their credentials |
| Receipts overstate what is known for third-party agents | The *observed* and *reported* labels, and the git diff as ground truth |
| Web Push is unreliable on iOS | The *Needs you* list as the fallback; native shell later (route R2) |
| One maintainer; this competes with the measurement work | D7: campaigns keep priority, and this plan pauses while one runs |
| Phone access to agents with shell | Per-device tokens, revocation, Host allowlist, Tailscale only, *Ask* mode by default |

## 9. Decisions

All taken as recommended on 2026-12-23.

| Id | Question | Options | Recommendation |
| --- | --- | --- | --- |
| D1 | What the app is | (a) narrow: start, approve, review, keep, across three agents; (b) a full control plane like T3 Code, with terminal, editor and files; (c) no app, only `hone acp` plus an audit exporter used inside T3 Code | **(a).** (b) competes head on with a funded project; (c) loses the local-model setup and the phone review flow |
| D2 | Who the first release is for | (a) developers who can install Tailscale on computer and phone; (b) anyone, which needs a relay and store apps | **(a).** A relay is a hosted service with its own security work; revisit after P5 |
| D3 | How Claude Code and Codex are driven | (a) ACP adapters; (b) their headless CLIs (minimal GUI plan D2) | **(a), if S1 passes.** Only ACP gives approvals from the phone, and one code path for both |
| D4 | Default mode for a new task | (a) *Ask* before commands and edits outside the worktree; (b) *Auto-edit*; (c) full access | **(a).** Approvals are cheap with push, and the campaign showed that guards which only block get worked around |
| D5 | Where kept work goes | (a) a commit on `hone/<task>`, pull request optional; (b) merged into the current branch | **(a).** Nothing lands on the user's branch without a second look |
| D6 | Phone app | (a) installed web app with Web Push; (b) native apps now | **(a).** Already built in Phase A; native only if push falls short |
| D7 | Timing | (a) this plan from 5 January, the ACP plan after it, campaigns first; (b) the ACP plan first (from 2 February), then this; (c) interleave | **(a),** since this is now the focus. The ACP SDK work in P1 is shared with the ACP plan, which gets shorter |

## 10. Sources

- Claude Code Remote Control: https://code.claude.com/docs/en/remote-control
- ACP Registry announcement: https://zed.dev/blog/acp-registry
- ACP Registry snapshot (adapters `claude-acp`, `codex-acp`): https://cdn.agentclientprotocol.com/registry/v1/v2026.09.07-50f99cd/registry.json
- T3 Code: `docs/research/t3code-comparison-2026-12.md` and https://github.com/pingdotgg/t3code
- Store pages, claims not checked: Omnara https://apps.apple.com/app/id6748426727,
  Remote Codetrol https://apps.apple.com/app/id6755246569,
  Forge Remote https://apps.apple.com/app/id6760141378,
  CodeVibe https://apps.apple.com/app/id6756500217
