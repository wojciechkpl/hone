# honed Host check: spec

Status: spec, 2026-12-23; review fixes marked "(review fix)". Closes gap G10 of `docs/plans/hone-apps-2026-12.md`. The phone plan (`docs/plans/phone-coding-agents-2026-12.md` §5.5) needs it.

## Problem

`honed` checks neither `Host` nor `Origin`, and on a loopback bind it needs no token. Here is how a web page in a browser on the same machine can drive it:

1. The page's domain first resolves to the attacker's server.
2. It then resolves to `127.0.0.1` (DNS rebinding).
3. The browser now treats `http://evil.example:3117` as the page's own origin. Its requests reach `honed` with `Host: evil.example:3117`.
4. CORS doesn't apply, and the page can `POST /run` with shell tools.

**The fix:** `honed` answers only to host names it knows.

## Behaviour

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart TD
  R["Request"] --> H{"Host header?"}
  H -->|"none"| A2{"URI authority?"}
  A2 -->|"none"| OK["Pass on"]
  A2 -->|"yes"| P
  H -->|"one"| P["Parse: strip port, lower-case,<br/>drop one trailing dot"]
  H -->|"several"| NO["403, JSON error"]
  P -->|"malformed"| NO
  P --> L{"Allowed?<br/>always-allowed set,<br/>HONE_ALLOWED_HOSTS, extras"}
  L -->|"yes"| OK
  L -->|"no"| NO
  OK --> RL["Rate limit, then auth, then route"]
```

### H1. Always allowed

These names are allowed with no setting, because a rebinding page can't use them. A browser resolves `localhost` names itself, and an IP-literal origin isn't an attacker's domain.

- `localhost` and any name ending in `.localhost`.
- Any IPv4 literal (`127.0.0.1`, `192.168.1.5`, `100.64.0.7`).
- Any IPv6 literal in brackets (`[::1]`, `[fd7a:115c:a1e0::1]`).

### H2. `HONE_ALLOWED_HOSTS`

A comma-separated list of further names.

- **Entries:** each entry is trimmed and empty entries are ignored. Matching is case-insensitive, and one trailing dot is ignored on both sides.
- **Exact names:** `mac.tailnet.ts.net` matches only that name.
- **Wildcards:** `*.example.com` matches any name ending in `.example.com`, at any depth, but not `example.com` itself.
- **Turning the check off:** `*` alone allows every host, even when other entries are present. honed prints this warning at start-up:
  `honed: warning: HONE_ALLOWED_HOSTS=* turns off the Host check, which protects against DNS rebinding`
- **Invalid entries:** honed refuses to start (exit 2) on an entry that has any of the following:
  - a scheme (`https://…`);
  - a port (`name:3117`);
  - a path;
  - a `*` anywhere except as a leading `*.`;
  - a character outside `[A-Za-z0-9.-]` after the leading `*.`;
  - an empty label (`a..b`).

  The message names the entry and the expected form:
  `honed: HONE_ALLOWED_HOSTS entry "https://mac.tailnet.ts.net" isn't a host name; give only the name, for example mac.tailnet.ts.net`
- **IP literals:** entries that are IP literals are accepted and change nothing, because H1 already allows them. This includes IPv6 with or without brackets (`[::1]`, `::1`, `fd7a:115c:a1e0::1`). (review fix)
- **Wildcards over shared domains:** a wildcard is safe only over a domain where no one else can create names. For example, `*.ts.net` is safe, but `*.duckdns.org` is not, because anyone can create a name there and point it at `127.0.0.1`. The docs say this.

### H3. Names honed adds itself

- `HONE_BIND`, when it is a name rather than an IP literal or `0.0.0.0` (for example `HONE_BIND=myhost.local`).
- The bore server's host name (`bore.pub` by default), when honed uses the bore tunnel backend. A browser reaching a bore tunnel sends `Host: bore.pub:<port>`. A page can't rebind `bore.pub`, which the attacker doesn't control.

### H4. Reading the request's host

- **Missing host:** if there is no `Host` header, honed reads the host from the request URI's authority (HTTP/2 `:authority`). If both are missing, the request passes. Browsers always send one, and HTTP/1.0 clients and in-process tests may not.
- **Several hosts:** more than one `Host` header means a 403.
- **Port:** the port is ignored. For `[v6]:port`, the host is what's inside the brackets. For `name:port`, it is the part before the last `:`, and the port must be all digits. `name:abc`, an empty host (`Host: :3117`), and anything that isn't visible ASCII all get a 403.
- **Absolute-form request line** (`GET http://name/ HTTP/1.1`): its authority must be allowed as well as `Host`. A request is refused if either is refused. Browsers never send this form to an origin server; this is hardening. (review fix)
- **`X-Forwarded-Host`:** ignored. A direct client controls it, and Tailscale Serve already passes the original `Host` through.

### H5. Where it runs

- **Every route:** the check applies to every route, including `/health`, `/ui/*`, `/openapi.json` and `/`.
- **Order:** it runs before rate limiting and before auth. A request with a refused host gets a 403 whatever its token, path or method, and it doesn't count against the rate-limit bucket.
- **Body-size cap:** the existing cap stays outermost.

### H6. Refusal

- **Status and body:** 403, with the usual JSON body `{"error": "…"}`:
  `Host not allowed: evil.example. To reach honed by this name, add it to HONE_ALLOWED_HOSTS (comma-separated) and restart honed.`
- **Echoed name:** the message echoes the parsed name, lower-cased and without its port, only when it is at most 253 characters of `[a-z0-9.-]`. Otherwise it reads `Host not allowed. To reach honed by a name, …` with no echo.

### H7. Start-up line

honed prints one line on stderr, next to the model line:

- **No extra names:** `honed: answering to localhost and IP addresses; set HONE_ALLOWED_HOSTS to add a host name`
- **Extra names** (H2 and H3, normalised, in order, without duplicates): `honed: answering to localhost, IP addresses and mac.tailnet.ts.net, bore.pub`
- **With `*`:** only the warning in H2.

## API (crate `hone-server`)

```rust
// crates/hone-server/src/host_check.rs, re-exported from lib.rs
#[derive(Clone, Debug, Default)]
pub struct HostAllowlist { /* always-allowed set (H1) + extra names */ }

#[derive(Debug, thiserror::Error)]
pub enum HostAllowlistError { /* Display: the H2 message, naming the bad entry */ }

impl HostAllowlist {
    /// H1 plus the entries of a HONE_ALLOWED_HOSTS value (H2).
    pub fn parse(value: &str) -> Result<Self, HostAllowlistError>;
    /// What honed uses: H1, the optional HONE_ALLOWED_HOSTS value (H2),
    /// and HONE_BIND when it is a name (H3).
    pub fn for_daemon(allowed_hosts: Option<&str>, bind_host: &str)
        -> Result<Self, HostAllowlistError>;
    /// Add one entry with H2's rules (exact name or `*.suffix`).
    pub fn with_name(self, entry: &str) -> Result<Self, HostAllowlistError>;
    /// `host` is a raw Host header value, port allowed (H4).
    pub fn allows(&self, host: &str) -> bool;
    pub fn allows_all(&self) -> bool;
    /// Extra entries, normalised, in order, without duplicates (for H7).
    pub fn extra_names(&self) -> Vec<String>;
    /// The H7 line, or the H2 warning when `*` is set.
    pub fn startup_line(&self) -> String;
}
```

- **`AppState`:** `allowed_hosts: HostAllowlist` (default `HostAllowlist::default()`, so H1 only) and `with_allowed_hosts(self, HostAllowlist) -> Self`.
- **`BoreTunnelManager`:** `server_host(&self) -> &str`. This returns `"bore.pub"` for `new()` and the given name for `with_server(…)`, with any port removed.
- **`ServerError`:** gains a variant for H6.
- **`honed`:** `bins/honed/src/main.rs` builds the list with `for_daemon`. When it uses the bore backend, it adds `server_host()`. It prints `startup_line()`, sets the list on the state, and exits 2 with the H2 message on an error.

## Docs

- **`honed --help`:** a `HONE_ALLOWED_HOSTS` line.
- **`docs/configuration.md`:** an environment table row.
- **`docs/tutorials/hone-on-your-phone.md`:**
  - the `honed` command sets `HONE_ALLOWED_HOSTS=<host>.<tailnet>.ts.net`, because Tailscale Serve passes the original `Host` through;
  - a troubleshooting row for "Host not allowed".
- **`docs/tutorials/server-and-remote.md`:** LAN names, reverse proxies, and the bore tunnel.
- **Distributed setups:** `docs/getting-started.md`, `docs/onboarding/cheatsheet.md` and `docs/onboarding/from-codex-cli.md` say that a coordinator reached by name needs that name in `HONE_ALLOWED_HOSTS`.
- **CHANGELOG** (Security, Changed) and the README "What's new" line.

## Not in scope

- `Origin` checks and CORS.
- Auto-detecting the Tailscale name. The phone plan's pairing step can do that later.
- Per-route exemptions.
