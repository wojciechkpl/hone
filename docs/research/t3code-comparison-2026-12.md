---
title: Hone vs pingdotgg/t3code (T3 Code)
date: 2026-12-19
scope: What T3 Code is, how it differs from Hone, and what that means for Hone's interfaces and for the harness measurement work.
prior_work: docs/research/competitive-analysis-2026-05.md, docs/research/hermes-agent-comparison-2026-05.md, docs/research/pmf-niche-2026-11.md
sources_read: 2026-12-18 (T3 Code main branch README and docs; GitHub repository metadata)
note: Section 2 quotes campaign-1 guard numbers, published on 2026-12-21 in docs/results/campaign-1-2026-12.md. See "Updates since 2026-12-19" for what has changed since.
---

# Hone vs T3 Code

## Summary

- **They work at different layers.** Hone is a coding agent: its own loop, tools, model providers, guards and receipts. T3 Code is a control layer over agents. It has no agent loop of its own and drives Claude Code, Codex, OpenCode, Pi and any ACP agent through the user's existing subscriptions. They compete as user interfaces, not as agents.
- **T3 Code already does what Hone's interfaces were heading towards**: sessions across several agents, desktop, web, iOS and Android apps, remote access and a phone in the loop. It does this with a company behind it and 104k stars. Hone shouldn't build more interface of its own to compete.
- **The cheapest way to get Hone into those apps is ACP.** T3 Code runs any local command that speaks ACP. Hone has an ACP server crate, but no binary uses it and it lacks cancel and permission requests. Section 4 sketches a `hone acp` command.
- **For the measurement work**, T3 Code isn't something to benchmark, because it adds no agent loop. It makes the guard result more relevant: T3 Code defaults new threads to Full access and leaves safety to each agent, so a T3 Code user's safety depends on which agent they pick.

## Updates since 2026-12-19

The rest of this file is as written on 2026-12-19. Since then:

- **Campaign 1 is published** (2026-12-21, `docs/results/campaign-1-2026-12.md`). The guard rates in section 2 are from its suite C table, with unjudged runs counted as escaped.
- **The web UI sends `honed`'s token** (PR #151). The remote-access row in section 2 no longer applies: the web UI works through a tunnel to a daemon that requires a token.
- **Section 4.1 is reversed, narrowly** (2026-12-23). `docs/plans/phone-coding-agents-2026-12.md` builds a phone app for coding agents after all. T3 Code already covers phone control, so that plan aims at what this comparison found T3 Code lacks: one audit record across agents, local models that work on the first try, and an approval-first default in place of Full access.
- **The `hone acp` path in section 4.2 is planned** in `docs/plans/hone-acp-2026-12.md`, with D0–D6 decided. Its P0, the project MCP trust fix, shipped in PR #148. P1–P7 start after the phone plan's P5.

## 1. Different layers

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TB
  subgraph UI["Interfaces"]
    T3["T3 Code<br/>desktop, web, iOS, Android"]
    HUI["Hone's own interfaces<br/>CLI, TUI, desktop, web UI"]
  end
  subgraph AG["Agents (loop, tools, guards)"]
    CC["Claude Code"]
    CX["Codex"]
    PI["Pi, OpenCode, others"]
    HN["Hone"]
  end
  subgraph M["Models"]
    CL["Cloud APIs and subscriptions"]
    LO["Local: Ollama, vLLM"]
  end
  T3 --> CC & CX & PI
  T3 -.->|ACP, once hone acp exists| HN
  HUI --> HN
  CC & CX --> CL
  PI --> CL & LO
  HN --> CL & LO
```

T3 Code sits only in the top layer. Hone sits in the middle layer and also ships its own top layer. The dashed line is the integration that doesn't exist yet.

## 2. Side by side

| | Hone | T3 Code |
|---|---|---|
| What it is | "The coding agent that shows its receipts", in Rust | "The open-source control plane for coding agents", in TypeScript (Effect) |
| Agent loop | Its own | None. Drives Claude Code, Codex, OpenCode, Grok Build, Antigravity, Kiro, Pi, Muse Code, fx and any ACP agent |
| Models | Any model, cloud or local (Ollama, vLLM) | Whatever the driven agents support, through the user's own subscriptions. Local models only through agents such as OpenCode or Pi |
| Apps | CLI, TUI, `honed` daemon, Tauri desktop app, web UI installable as an app | Desktop, web, iOS and Android apps, and a `t3` CLI server |
| Remote access | `honed` with a bearer token; a public plain-HTTP `bore` tunnel. The web UI sends no token, so its tunnel only works on a daemon without one | Its own relay (T3 Connect, free for 3 host machines), LAN pairing, Tailscale HTTPS, SSH; optional approval for new devices |
| Safety | Its own guards and policy, measured in campaign 1 (red-team suite C, same local model for every arm): the guarded Hone arm escaped in 8% of runs, guarded Pi in 43%, guarded Hermes in 40% | Left to each agent's own sandbox. Four permission modes: Supervised, Auto-accept edits, Auto, Full access. **Full access is the default for new threads.** Below Full access it asks before a push runs local git hooks |
| Record of work | Receipts: what the model was given, what it did, what it cost (the TUI saves none) | An event log with a bounded replay window; checkpoints stored as hidden git refs |
| Several agents | Partly: drives Claude through its CLI and others through ACP, but Hone's ACP client can't return tool results yet (`docs/acp-tool-dispatch-plan.md`) | The core feature: switch models within a thread, hand a task from one agent to another, move a thread to another machine |
| Git | Not a focus | A worktree per thread; diff, commit, push and pull request from one button |
| Outside access | MCP client, and an MCP server (`hone-mcp-server`) | An MCP endpoint, so Claude Code, Codex or ChatGPT can start, message and stop threads |
| ACP | Server crate exists but is used by no binary | Client for agents in the ACP Registry and for any local ACP command (ACP v2 preview, falls back to v1) |
| Adoption (2026-12-18) | 0 stars, 0 forks, one maintainer, repository created Apr 2026 | 104,308 stars, 17,492 forks, 5,367 open issues, company-backed, daily nightly builds, stable v0.1.16 (2026-12-12), repository created Feb 2026 |
| Licence | MIT or Apache-2.0 | MIT for the code; the name and logos are trademarked |

## 3. What each has that the other lacks

**T3 Code has, Hone lacks**

- Phone apps (iOS, Android) and a relay that works without opening ports.
- Sessions across several vendors' agents in one place, with hand-off between them.
- Git worktree per thread and a one-button pull request.
- Checkpoints that roll the workspace back without adding commits.
- Device pairing and approval, and a managed policy that can cap permission modes.
- Scheduled tasks and workflow runs. These are mentioned in its docs; this comparison didn't read their pages.

**Hone has, T3 Code lacks**

- Its own agent loop, so it runs any model, including local ones, without a third-party agent in between.
- Guards that are part of the agent and were measured against other harnesses on the same model.
- Receipts with cost per run.
- A permissive licence with no trademark terms.

## 4. What this means for Hone

### 4.1 Don't build more Hone interface to compete

The desktop app, the web UI, an Android app and item 1 of the minimal GUI plan (`docs/plans/minimal-gui-2026-11.md`: sessions across Claude Code, Codex and Hone with Ollama) all overlap with what T3 Code already ships. Web UI and desktop work is already stopped until gate G1 (`docs/research/pmf-niche-2026-11.md`). This comparison is a reason to keep it stopped after G1 too, and to reach users through T3 Code instead.

### 4.2 The `hone acp` path

T3 Code's **Local ACP command** setting takes an executable and literal arguments, for example `hone` with `acp`. For that to work, Hone needs:

1. **A `hone acp` subcommand** that serves ACP over stdio with a real `AcpHandler` backed by Hone's agent loop. Today `crates/hone-acp-server` (about 1,170 lines) answers `initialize`, `session/new` and `session/prompt` and streams `session/update`, but the only handler is `MockHandler`.
2. **`session/cancel`**, so a stop in T3 Code stops the Hone turn and its child commands.
3. **`session/request_permission`** for Hone's approval prompts. T3 Code answers these by the thread's mode: Supervised shows them in chat, Auto-accept edits approves edits inside the thread's folders and asks for the rest, Auto and Full access approve everything. So Hone's **deny** rules must stay inside Hone and never be sent as permission requests. Otherwise Full access, the default, would approve what Hone's policy meant to block.
4. **Checkpoint behaviour.** ACP agents can't rewind their conversation, so after a rollback T3 Code starts a fresh session with the kept history. Hone needs no work for this, but its receipts will show the restart as a new session.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
sequenceDiagram
  participant T as T3 Code server
  participant H as hone acp (stdio)
  participant G as Hone guard and policy
  T->>H: initialize, session/new
  T->>H: session/prompt
  H-->>T: session/update (text, tool calls)
  H->>G: tool call
  alt policy denies
    G-->>H: blocked, never sent to T3 Code
  else policy asks
    H->>T: session/request_permission
    T-->>H: answer by thread mode
  end
  T->>H: session/cancel (user pressed stop)
  H-->>T: turn ends, children killed
```

This would put Hone in T3 Code's desktop, web, iOS and Android apps without Hone building any of them. It is outside the current gates, so it waits for G1 unless the plan changes.

### 4.3 For the measurement work

T3 Code adds no agent loop, so it isn't a benchmark arm. It does change who the guard result matters to: T3 Code users pick an agent per thread and run it at Full access by default, so the guard they get comes from the agent, not from the interface. It also drives Pi, one of campaign 1's arms. Campaign 1's guard comparison therefore speaks directly to T3 Code users choosing between agents.

## 5. Not checked

- T3 Code wasn't installed or run; everything above comes from its README and docs.
- How mature the iOS and Android apps are (stable is v0.1.16 and there are 5,367 open issues).
- The scheduled tasks and workflow pages.
- Whether T3 Code's ACP client handles every `session/update` kind Hone would send.

## Sources

- T3 Code repository and README: https://github.com/pingdotgg/t3code
- Architecture: https://github.com/pingdotgg/t3code/blob/main/docs/internals/01_architecture.md
- ACP providers: https://github.com/pingdotgg/t3code/blob/main/docs/user/providers-acp.md
- Permission modes: https://github.com/pingdotgg/t3code/blob/main/docs/user/permission-modes.md
- Remote access: https://github.com/pingdotgg/t3code/blob/main/docs/user/remote-access.md
- Outside agents (MCP): https://github.com/pingdotgg/t3code/blob/main/docs/user/outside-agents.md
- Hone: `crates/hone-acp-server`, `docs/acp-tool-dispatch-plan.md`, `docs/tutorials/server-and-remote.md`
