# Hone apps, Phase A: spec for A0–A2

Status: spec, 2026-12-21, amended the same day after two code reviews (rules marked **R2** and **R3**). Covers steps A0, A1 and A2 of `docs/plans/hone-apps-2026-12.md`.
A3 waits for the reopened D3, and `honed` model support waits for D6. A4 is a how-to and A5 is the
device check; neither has a contract here.

## A0. Test runner and Content Security Policy

### Web UI test runner

- `apps/webui` dev dependencies gain `vitest` (^5.1.2) and `jsdom` (^31.3.0), recorded in
  `package-lock.json`.
- `package.json` gets the script `"test": "vitest run"`.
- The vitest setup uses the `jsdom` environment and picks up `src/**/*.test.ts`.
- `npm run build` and `npm run typecheck` still pass, and test files don't end up in the bundle.
- **R2:** Node types reach test files only. The app's `tsconfig.json` excludes `src/**/*.test.ts`
  and `src/**/*.test.tsx`; a `tsconfig.test.json` covers them with Node types, and
  `npm run typecheck` checks both. vitest picks up `*.test.ts` and `*.test.tsx`.
  `package.json` gets `"engines": { "node": "^22.22.2 || ^24.15.0 || >=26" }`, jsdom's range.

### CSP on `/ui`

- `crates/hone-server/src/webui.rs` defines `pub(crate) const WEBUI_CSP: &str` with exactly this value:

  ```text
  default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'
  ```

  Each exception is there for a reason:
  - `'wasm-unsafe-eval'`: Shiki's Oniguruma engine compiles WebAssembly.
  - **R2:** `style-src-attr 'unsafe-inline'`: Shiki's highlighted HTML sets `style` attributes. `<style>` elements stay blocked; the bundle creates none.
  - Nothing is loaded from another origin, and no image is a `data:` URL.
- Every response that serves a file under `/ui` carries two headers: `content-security-policy` set to `WEBUI_CSP`, and `x-content-type-options: nosniff`. That covers the index, a hashed asset and the SPA fallback.
- Nothing is required of the plain-text 404 sent when the web UI isn't bundled.
- **R2:** no code path serves a file without both headers. The builder-failure fallback in
  `embedded_file_response` either carries them too or is removed.
- **R2:** a router-level test (`crates/hone-server/tests/webui_routes.rs`): when `GET /ui`, `GET /ui/`
  and a deep link such as `GET /ui/sessions/abc` answer 200, the response carries the exact CSP
  string and `nosniff`.

## A1. The token on every call

The web UI is always served by the `honed` it talks to (D1 picked R1), so every request goes to a
relative path on the same origin.

### `src/lib/settings.ts`

- `Settings` is `{ fontSize: FontSize; token: string }`. `daemonUrlOverride` is removed.
- `load()` takes `token` from the stored JSON when it is a string, and `""` otherwise. Any other
  stored key, such as an old `daemonUrlOverride`, is dropped.
- `update({ token })` saves to the existing `localStorage` key `hone-webui:settings`.
- The token is never written anywhere else: not IndexedDB, not the console.
- **R2:** `export const tokenEpoch: Accessor<number>` starts at `0`. `update(patch)` adds one when
  `patch.token`, trimmed, differs from the current token, trimmed. `resetAll()` adds one when the
  token was not empty. Nothing else changes it.
- **R3, replaces the `update` part of R2: the epoch waits for typing to stop.** Every keystroke in
  the token field calls `update({ token })`. Raising the epoch on each one would reload every
  list keyed on it per keystroke, about 190 requests for a 64-character token, past `honed`'s
  100 a minute shared by all devices behind Tailscale Serve.
  - `update(patch)` saves `patch.token` at once, so the next request sends it.
  - `export const TOKEN_SETTLE_MS = 400`. The epoch is raised `TOKEN_SETTLE_MS` after the last
    `update` that carried a token; each such call restarts the wait.
  - When the wait ends, the epoch goes up by one only if the trimmed token differs from the
    trimmed token at the last raise (at start, the stored token). Typing a token and deleting it
    again within the wait raises nothing.
  - `resetAll()` cancels a pending wait. It raises the epoch at once when the trimmed token at
    the last raise was not empty, and not otherwise.
  - The new settings are in place before the epoch changes (unchanged from R2).

### `src/lib/api.ts`

- `export const UNAUTHORIZED_MESSAGE = "This daemon needs a token. Open Settings and paste it.";`
- `export function authHeaders(): Record<string, string>` returns
  `{ authorization: "Bearer <token>" }` when the trimmed token is not empty, and `{}` otherwise.
  The trimmed token is what's sent. **R2:** a token holding any character outside visible ASCII
  (`\x21`–`\x7e`) is not sent at all (`{}`), so the daemon answers 401 and the banner shows,
  instead of `fetch` throwing on an invalid header value.
  **R3:** a leading `Bearer` followed by whitespace, in any letter case, is removed from the
  trimmed token before that check, so a pasted `Bearer abc…` sends `Bearer abc…` once.
- `export async function apiFetch(path: string, init?: ApiInit): Promise<Response>` is the only
  function in `src/` that calls `fetch`. **R2:** `export type ApiInit = Omit<RequestInit, "headers"> & { headers?: Record<string, string> }`,
  so a `Headers` object or tuples don't type-check.
  - It requests `path` exactly as given. **R2:** a `path` that doesn't start with `/`, or starts
    with `//`, is rejected (the promise rejects with an `Error`) and nothing is sent.
    **R3:** so is a path whose resolved origin, `new URL(path, location.origin).origin`, isn't
    `location.origin`. Browsers read `\` as `/` and drop tabs and line breaks, so `/\evil.example/x`
    and `/\t/evil.example/x` would otherwise leave the origin, carrying the token.
  - It merges `authHeaders()` into `init.headers` and keeps the caller's other headers. **R2:** a
    caller header named `authorization` in any letter case is dropped, so only one is sent.
  - **R2, flag rules:**
    - `export const PUBLIC_PATHS: ReadonlySet<string>` holds `"/health"`. A response to a path
      whose part before any `?` is in the set never changes the flag.
    - The request records `tokenEpoch()` when it is sent. If the epoch has changed by the time
      the response arrives, the response never changes the flag.
    - Otherwise status 401 sets the flag, any 2xx clears it, other statuses leave it alone.
  - A network error rejects, as `fetch` does.
- `export const unauthorized: Accessor<boolean>` (Solid), `false` at start. **R2:** it is true only
  when the flag was set during the current `tokenEpoch`: changing the token hides the banner until a
  request sent with the new token gets a 401.
- **R2:** components whose data needs the token read `tokenEpoch()` as a resource source, so they
  load again after the token changes. At least the agent list (`AgentSelector`); checked in A5.
- These keep their current behaviour, minus the bearer parameter, and go through `apiFetch`:
  - `getJson<T>(path)`
  - `postJson(path, body)`
  - `fetchText(path)`
  - `deleteRequest(path)`
- On a 401, `getJson` and `fetchText` throw `new Error(UNAUTHORIZED_MESSAGE)`. Any other non-OK
  status keeps the current `` `${path} → ${status}` `` message.
- The `baseUrl` export is removed.

### `src/lib/sse.ts`

- The signatures become `streamRun(body, handlers)` and `streamOrchestrate(body, handlers, options?)`,
  with no `baseUrl` or `bearer` parameter. Both go through `apiFetch`:
  - `POST /run`;
  - `POST /orchestrate`, with `?dry_run=true` when `options.dryRun` is set.
- Headers: `content-type: application/json`, `accept: text/event-stream`, and the auth header.
- On a 401: `handlers.onError(UNAUTHORIZED_MESSAGE)`, then `handlers.onClose()`. Everything else is unchanged.

### Interface (checked in A5, not by unit tests)

- In `SettingsPanel`, the "API base URL" field and its note give way to a password field labelled
  "Daemon token", bound to `settings().token`, with `autocomplete="new-password"` (R2). One line under it: "Only needed when honed has
  HONE_AUTH_TOKEN set. Stored in this browser only."
- In `App`, while `unauthorized()` is true, a banner at the top shows `UNAUTHORIZED_MESSAGE`, with a
  button that opens Settings.
- Every call site uses the new signatures, and none passes a token.

### Structural checks (unit tests)

- **R2:** with comments stripped, no `.ts`, `.tsx`, `.js`, `.jsx` or `.mjs` file under `src/`,
  apart from `src/lib/api.ts` and test files, matches `\bfetch\b` or
  `\b(EventSource|XMLHttpRequest|WebSocket|sendBeacon)\b`. A new call, an alias or another
  transport can't skip the token.
- No file under `src/` mentions `daemonUrlOverride`.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
sequenceDiagram
  participant C as Component
  participant A as api.ts apiFetch
  participant S as settings.ts
  participant H as honed
  C->>A: getJson("/agents")
  A->>S: token?
  S-->>A: "abc" (trimmed)
  A->>H: GET /agents, authorization: Bearer abc
  alt 401
    H-->>A: 401
    A->>A: unauthorized = true
    A-->>C: throws UNAUTHORIZED_MESSAGE
    Note over C: App shows the banner, Settings button
  else 2xx
    H-->>A: 200 JSON
    A->>A: unauthorized = false
    A-->>C: data
  end
```

## A2. Home-screen icons

- Files in `apps/webui/public/`, all generated from `favicon.svg` with `rsvg-convert`:
  - `apple-touch-icon.png`, 180×180;
  - `icon-192.png`, 192×192;
  - `icon-512.png`, 512×512;
  - `icon-maskable-512.png`, 512×512, with the mark inside the central 80 % on a solid `#1a1a1a` background.
- The icons in `manifest.json`, every `src` under `/ui/`:
  - the SVG, with purpose `any`;
  - the 192 and 512 PNGs, with purpose `any`;
  - `icon-maskable-512.png`, with purpose `maskable`.

  No entry combines `any maskable`.
- `index.html` gains `<link rel="apple-touch-icon" href="/ui/apple-touch-icon.png" />`.
- **R2:** `apple-touch-icon.png` is fully opaque and full-bleed: a solid `#15171c` square with the
  mark, no transparent pixels, because iOS fills transparency with black before its own corner mask.
- Unit tests read the files from disk and take PNG sizes from the IHDR chunk. They check that:
  - every manifest `src` maps to a file in `public/`;
  - each PNG's real size matches the size it declares;
  - there are a 192 and a 512 PNG with purpose `any`, and one `maskable` icon;
  - the apple-touch-icon link is present, and its file is 180×180.
  - **R2, pixels** (decoded with `node:zlib`; the PNGs are non-interlaced, 8-bit RGB or RGBA):
    - the maskable icon is opaque `#1a1a1a` everywhere outside the central 80 % square, and its
      centre pixel isn't;
    - every icon has more than one colour;
    - `apple-touch-icon.png` has no pixel with alpha below 255.

## Out of scope

- A3, the desktop app, waits for D3.
- `honed` model providers (G9) wait for D6.
- No CORS and no daemon URL setting: D1 picked R1, so the UI is always same-origin.
