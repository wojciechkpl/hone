# Hone on the MacBook, iPhone and Android: plan

Status: plan, 2026-12-20. Nothing built. All five decisions taken as recommended (section 8),
2026-12-21: installed web app (R1), personal use, Mac app loads `/ui/`, `honed` on an always-on
machine, Phase A from 28 December (PR #148, project MCP trust, merged 2026-12-21). Phase B is not planned.

## 0. Timing

The 17 November positioning decision paused new web UI and desktop features, and the
`hone acp` plan (`docs/plans/hone-acp-2026-12.md`, D0) puts everything after its P0 fix
behind the paper. This plan asks for an exception. Phase A is small (about a week) and
mostly fixes bugs in surfaces that already ship. Phase B is a real product decision and
waits for D2.

## 1. Goal and non-goals

**Goal.** Use Hone from a MacBook, an iPhone and an Android phone: start a run, watch it
stream, approve or deny a step, read the files it touched, stop it.

**Non-goals.**

- Running the agent on the phone. iOS does not let an app start other programs, and Hone's
  shell tool, MCP servers and sandbox all need a computer. The phone is a remote control
  for a `honed` that runs on a computer.
- A second UI. Every surface shows the existing SolidJS web UI (`apps/webui`). Fixes land
  once and reach all three devices.
- Opening `honed` to the public internet.

## 2. What exists today

| Piece | State |
| --- | --- |
| `apps/hone-desktop` | Tauri 2.11 shell. Builds `.app` and `.dmg` for macOS. Starts or connects to `honed`, tray icon, graceful stop (PRs #99, #100). Its own page (`dist/`, plain JavaScript) chats through Rust commands: turns, multi-agent runs, step approvals, cancel. It also has views the web UI lacks: evals, provenance, memory, sandbox policies, the MCP marketplace and install, agent fork, a daemon switcher. Its README still calls it a placeholder. (Corrected 2026-12-21.) |
| `apps/webui` | SolidJS web UI, served by `honed` at `/ui`. Has a PWA manifest and a service worker, so a browser can add it to the home screen. |
| `honed` auth | Bearer token from `HONE_AUTH_TOKEN`. A token is required for a non-loopback bind unless `HONE_ALLOW_UNAUTH=1`. Loopback needs none. |
| Release pipeline | `apps/hone-desktop/ci/desktop-release.yml` exists but is not installed in `.github/workflows/`. Actions are off for the repo. |
| Tooling on the build Mac | Xcode 16.4, Android SDK with NDK, Rust targets for iOS (device and simulator) and Android. No `tauri-cli`. |

### Gaps found while writing this plan

| Id | Gap | Where | Effect |
| --- | --- | --- | --- |
| G1 | The web UI sends no bearer token. All 16 calls pass `null`; `fetchText` and `deleteRequest` take no token at all. | `apps/webui/src/lib/api.ts`, `ChatPanel.tsx:357`, others | The web UI works only against a `honed` with no token. |
| G2 | The "daemon URL" setting is saved but never used; `baseUrl` is always `""`. | `lib/settings.ts`, `lib/api.ts:8` | The web UI can only talk to the `honed` that served it. |
| G3 | `honed` sends no CORS headers. | `crates/hone-server` | A page from another origin (a phone app's web view) cannot call `honed`. |
| G4 | The manifest lists one SVG icon. There is no `apple-touch-icon` and no 192 px or 512 px PNG. | `apps/webui/public/manifest.json`, `index.html` | iPhone home-screen icon is a page screenshot; Android may not offer "Install". To check on devices. |
| G5 | ~~The desktop app does not show the web UI.~~ Wrong, corrected 2026-12-21: the desktop app has its own working chat page and more views than the web UI. | `apps/hone-desktop/dist/` | The Mac app exists. D3 is reopened. |
| G6 | App Store and TestFlight uploads need Xcode 26 and the iOS 26 SDK since 28 April 2026. Google Play needs target API 36 since 31 August 2026. | build Mac | Store builds need an Xcode upgrade first. The disk is 98 % full. |
| G7 | A laptop that sleeps takes `honed` with it. | deployment | The phone loses its daemon whenever the lid closes. |
| G8 | The web UI has no test runner and no Content Security Policy. | `apps/webui/package.json`, `/ui` responses | Fixes there are untested, and a stored token has no CSP behind it. |
| G10 | `honed` checks neither `Host` nor `Origin`, and on loopback it needs no token (found 2026-12-21). | `crates/hone-server` | A web page open in a browser on the host can reach a token-less `honed` through DNS rebinding and start runs with shell tools. The how-to must require `HONE_AUTH_TOKEN`; a `Host` allowlist in `honed` is a follow-up. **2026-12-23:** the allowlist is specified in `docs/plans/honed-host-check-spec.md` (`HONE_ALLOWED_HOSTS`). |
| G9 | `honed` runs turns only on Anthropic models with `ANTHROPIC_API_KEY`; any other model id is a 400 (found 2026-12-21). | `crates/hone-server/src/execution.rs` `run_model_id`, provider built from `provider_key` | Without an Anthropic key, no surface (web UI, phones, desktop app) can run a turn, whatever model the user config names. |

## 3. Routes compared

| Route | New code | Store listing | Approval notifications | Cost | Time |
| --- | --- | --- | --- | --- | --- |
| **R1. Installed web app (PWA) over Tailscale** | G1, G2, G4, G8 fixes; a how-to | No | Only while open (web push on iOS needs a push server) | none | about a week with the Mac app |
| R2. Tauri 2 mobile shells around the web UI | R1, plus G3, a new `apps/hone-mobile` crate, keychain storage | Yes, after review | Local notifications while open; background needs APNs and FCM | Apple Developer Program, Play Console | 2–3 weeks plus review |
| R3. T3 Code through `hone acp` | the ACP plan, P1–P7 | T3 Code's own apps | T3 Code's | none | from 2 February, already planned |
| R4. Native Swift and Kotlin apps | two new UIs | Yes | Yes | as R2 | months. Rejected: three UIs to keep in step. |

R1 is the base for R2 and does not compete with R3: R3 serves people who already use
T3 Code, R1 and R2 serve people who use Hone's own UI.

## 4. Design

### 4.1 Topology

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  subgraph Devices
    MAC[MacBook<br/>hone-desktop window]
    IOS[iPhone<br/>home-screen web app]
    AND[Android<br/>installed web app]
  end
  subgraph Host[Always-on computer]
    TS[tailscale serve<br/>HTTPS :443]
    HD[honed<br/>127.0.0.1:3117]
    UI[/ui web UI/]
    HD --- UI
  end
  MOD[(model server<br/>Ollama or API)]
  IOS -- "HTTPS over tailnet" --> TS
  AND -- "HTTPS over tailnet" --> TS
  MAC -- "HTTPS over tailnet, or local sidecar" --> TS
  TS -- "loopback" --> HD
  HD --> MOD
```

- `honed` binds `127.0.0.1`. Tailscale Serve gives it an HTTPS name on the tailnet, which the
  service worker needs, and only tailnet devices reach it. Never Tailscale Funnel.
- Set a token (`HONE_AUTH_TOKEN`) always; the web UI sends it once G1 is fixed. It is not just a
  second lock on top of the tailnet: without it, a web page in a browser on the host can reach
  `honed` through DNS rebinding (G10).
- The host should be a machine that stays on (G7, D4). A Mac with the lid shut is not.

### 4.2 Web UI fixes (G1, G2, G4)

- One `apiClient` holds the base URL and the token and builds every request: `getJson`,
  `postJson`, `fetchText`, `deleteRequest`, `streamRun`, `streamOrchestrate`. No call site
  passes a token by hand.
- Settings gets a token field. The token lives in `localStorage` on the device (the page's
  own origin only) and is never written to IndexedDB history or logs.
- The base URL defaults to the page's own origin. `daemonUrlOverride` is either wired
  through the client or removed. Wired only if D1 picks R2, which needs it.
- A 401 shows "This daemon needs a token. Open Settings." instead of a failed fetch.
- Icons: 180 px `apple-touch-icon`, 192 px and 512 px PNG (one maskable) in the manifest,
  generated from `favicon.svg` and committed.

### 4.3 The Mac app (G5)

After the wizard picks a daemon, the window loads that daemon's `/ui/`. The page is then
same-origin with `honed`, so it needs neither G2 nor G3. The Rust side keeps the tray, the
sidecar supervisor and graceful stop. The window gets no Tauri IPC from the remote page
(capabilities stay limited to the local wizard page). This supersedes "the SolidJS web UI
lands in a later phase" in `apps/hone-desktop/README.md`.

### 4.4 Phone shells (R2 only, if D1 says so)

- New crate `apps/hone-mobile`, Tauri 2, iOS and Android only. The desktop crate pulls in
  tray and sidecar code that does not build or apply on a phone.
- It bundles the web UI build, so the page origin is the app's (`tauri://localhost` on iOS,
  `http://tauri.localhost` on Android, to be checked against the Tauri 2.11 docs). That needs
  G2 (base URL) and G3: `honed` answers CORS only for origins listed in a new
  `HONE_CORS_ORIGINS`, empty by default.
- The token goes in the iOS Keychain or Android Keystore through a Tauri plugin, not in
  `localStorage`.
- Store review: Apple reviews thin web wrappers under guideline 4.2, and a remote client for a
  self-hosted server needs a demo server the reviewer can reach. Plan a demo `honed` with a
  canned model before submitting.

## 5. Phases

| Phase | Work | Gaps | Test first? |
| --- | --- | --- | --- |
| A0 | Add vitest to the web UI; a CSP on `/ui` responses (Shiki's WASM needs `wasm-unsafe-eval`) | G8 | CSP: yes, `hone-server` test |
| A1 | Web UI API client: token and base URL on every call, 401 message | G1, G2 | yes, vitest |
| A2 | PNG icons and `apple-touch-icon` | G4 | no, checked on devices |
| A3 | ~~Desktop window loads the daemon's `/ui/`~~ (D3 reopened: keep the desktop app's own page). Fix its README, which still calls the page a placeholder; check it on the Mac in A5 | G5 | no, docs |
| A6 | `honed` runs the models the user config names: `default_model`, Anthropic, OpenAI and Ollama (spec `honed-models-spec.md`) | G9 | yes, `hone-providers` and `hone-server` tests |
| A4 | How-to: Hone on your phone with Tailscale Serve, iPhone and Android steps | — | no, docs |
| A5 | Device check: Mac app, iPhone Safari, Android Chrome (section 6) | — | — |
| B1 | `HONE_CORS_ORIGINS` allowlist in `honed` | G3 | yes |
| B2 | `apps/hone-mobile`: `tauri ios init`, `tauri android init`, bundle the web UI | — | build checks |
| B3 | Token in Keychain and Keystore | — | yes |
| B4 | Xcode 26, Apple Developer Program, TestFlight; Play internal testing, target API 36 | G6 | — |
| B5 | Store listing: demo daemon, privacy policy, screenshots, review | — | — |

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
gantt
  title Hone apps (B runs only if D1 picks R2)
  dateFormat YYYY-MM-DD
  axisFormat %d %b
  section A, all three devices
  A0 vitest and CSP            :a0, 2026-12-28, 1d
  A1 web UI token and base URL :a1, after a0, 2d
  A2 icons                     :a2, after a1, 1d
  A3 desktop README            :a3, after a1, 1d
  A4 phone how-to              :a4, after a3, 1d
  A6 honed runs config models  :a6, after a4, 3d
  A5 device check              :milestone, a5, after a6, 1d
  section B, store apps
  Gate D1 and D2               :milestone, g, after a5, 0d
  B1 CORS allowlist            :b1, after g, 1d
  B2 hone-mobile crate         :b2, after b1, 3d
  B3 token in keychain         :b3, after b2, 1d
  B4 Xcode 26 and TestFlight   :b4, after b3, 2d
  B5 store review              :b5, after b4, 7d
  section Already planned
  hone acp P1 onward           :c1, 2027-02-02, 20d
```

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
  A[Phase A: web UI fixes, Mac app, how-to] --> CHK{A5 device check passes?}
  CHK -- no --> FIX[fix, re-check] --> CHK
  CHK -- yes --> D{D1: phone route}
  D -- "R1, installed web app is enough" --> DONE[Done: three devices, one UI]
  D -- "R2, store apps" --> B[Phase B: CORS, hone-mobile, keychain, stores]
  D -- "R3, wait for T3 Code" --> C[hone acp plan, from 2 Feb]
```

## 6. Checks before a phase is called done

- Web UI tests (`vitest`, new in A0) and `npm run build` pass. `cargo test -p hone-desktop` and `cargo test -p hone-server` pass.
- On each device, against a `honed` with a token set behind Tailscale Serve:
  1. Install: Add to Home Screen on iPhone Safari; Install app on Android Chrome; open the Mac app.
  2. Send a prompt; tokens stream.
  3. A step that needs approval shows the approval card; Approve and Deny both work.
  4. Open a file the agent touched; the preview loads (this is the G1 regression for `fetchText`).
  5. Cancel a run mid-stream.
  6. Wrong token: the 401 message shows, nothing else breaks.
- Screenshots of each device go in the PR.

## 7. Risks

| Risk | Mitigation |
| --- | --- |
| A token in `localStorage` can be read by any script on the page. | Same origin as `honed` only; the CSP added in A0; Keychain in R2. |
| Someone binds `honed` to `0.0.0.0` without a token to "make the phone work". | The how-to says loopback plus Tailscale Serve, and `honed` already refuses an unauthenticated non-loopback bind. |
| Apple rejects the R2 app under guideline 4.2. | R1 does not depend on it; demo daemon and reviewer notes for R2. |
| Xcode 26 needs disk the build Mac does not have. | Free space first, or build on CI once Actions are back on. |
| iOS stops home-screen web apps in the background, so a long run is not watched. | The run continues on `honed`; reopening the app reloads the session. Background alerts are R2's job. |

## 8. Decisions

All taken as recommended on 2026-12-21. On the same day, D3 was reopened because its premise (G5) was wrong, and D6 was added for G9; both were then decided as recommended, also on 2026-12-21.

| Id | Question | Recommendation |
| --- | --- | --- |
| D1 | Phone route: R1 installed web app, R2 store apps, or R3 wait for T3 Code through `hone acp`? | **R1 now.** Choose R2 only if R1 falls short in daily use, most likely over background alerts. R3 goes ahead anyway from 2 February. |
| D2 | Who is it for: personal use, or listed in the App Store and Google Play? | **Personal use.** A listing brings the Apple Developer Program, review, a demo server and a privacy policy, and none of that serves the measurement work. |
| D3 | Mac app: load the daemon's `/ui/` (4.3), or bundle the web UI inside the app? | **Load `/ui/`.** No CORS, no second copy of the UI to keep in step. |
| D4 | Where does `honed` run for the phones? | **An always-on machine on the tailnet**, not the laptop. Not the benchmark box during a campaign. |
| D5 | When? | **Phase A after the P0 MCP trust fix merges**, from 28 December. Phase B, if chosen, before 2 February so it does not collide with `hone acp`. |
| D3 (reopened) | Mac app: the desktop app already has its own working page with more views than the web UI. Keep it, replace it with the daemon's `/ui/`, or keep it and add a menu item that opens `/ui/`? | **Keep it.** Decided 2026-12-21. A3 becomes: fix its README and check it on the Mac in A5. |
| D6 (new) | `honed` can run only Anthropic models (G9). Teach it the models the user config names (Ollama, OpenAI-compatible), or use an Anthropic key? | Decided 2026-12-21: **teach `honed` the configured models** (step A6) before A5, or the apps can't run a turn without a paid key. |
