# Server and Remote Access

Hone can run as a daemon (`honed`) that exposes an HTTP/2 REST API with Server-Sent Events (SSE) for real-time streaming. This enables remote access, web UIs, and integration with other services.

## Starting the Daemon

```bash
HONE_BIND=127.0.0.1 honed 7777
```

The daemon listens on `http://localhost:7777`. The port is a positional argument (default 3117). Without `HONE_BIND=127.0.0.1`, `honed` binds `0.0.0.0` and refuses to start unless `HONE_AUTH_TOKEN` is set.

`honed` has no config file of its own and serves plain HTTP only (from your `config.toml` it reads only `[pricing]`, plus the `[context]`, `[memory]` and `[retrieval]` tables, from your file and the working directory's `.hone/config.toml`, when it runs as a distributed worker); see [Daemon Configuration](#daemon-configuration) for the environment variables it reads.

## REST API Overview

The daemon provides these endpoints:

```mermaid
flowchart LR
    Client["Client<br/>(CLI, Web UI, Tool)"]
    
    subgraph API["HTTP/2 REST API"]
        Sessions["POST /sessions<br/>GET /sessions/{id}<br/>DELETE /sessions/{id}"]
        Turns["POST /sessions/{id}/turns<br/>GET /sessions/{id}/turns"]
        Events["GET /sessions/{id}/events<br/>(SSE)"]
        Health["GET /health<br/>GET /providers/health"]
    end
    
    Client -->|create session| Sessions
    Client -->|send prompt| Turns
    Client -->|stream events| Events
    Client -->|check status| Health
```

### Session Management

#### Create Session

```bash
curl -X POST http://localhost:7777/sessions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer YOUR_TOKEN" \
  -d '{
    "model": "anthropic:claude-opus-4-5",
    "system_prompt": "You are a helpful assistant"
  }'
```

Response:

```json
{
  "session_id": "sess_abc123",
  "model": "anthropic:claude-opus-4-5",
  "created_at": "2026-04-05T14:30:00Z"
}
```

#### Get Session Info

```bash
curl http://localhost:7777/sessions/sess_abc123 \
  -H "Authorization: Bearer YOUR_TOKEN"
```

Response:

```json
{
  "session_id": "sess_abc123",
  "model": "anthropic:claude-opus-4-5",
  "created_at": "2026-04-05T14:30:00Z",
  "turns_count": 5,
  "cost_usd": 0.34,
  "status": "active"
}
```

#### Delete Session

```bash
curl -X DELETE http://localhost:7777/sessions/sess_abc123 \
  -H "Authorization: Bearer YOUR_TOKEN"
```

Returns `204 No Content` on success.

### Running Turns

#### Send Prompt

```bash
curl -X POST http://localhost:7777/sessions/sess_abc123/turns \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer YOUR_TOKEN" \
  -d '{
    "input": "What is 2 + 2?"
  }'
```

Response (immediate, before streaming):

```json
{
  "turn_id": "turn_001",
  "session_id": "sess_abc123",
  "status": "streaming"
}
```

The actual response streams via Server-Sent Events (see below).

#### Get Turn History

```bash
curl http://localhost:7777/sessions/sess_abc123/turns \
  -H "Authorization: Bearer YOUR_TOKEN"
```

Response:

```json
{
  "turns": [
    {
      "turn_id": "turn_001",
      "role": "user",
      "content": "What is 2 + 2?"
    },
    {
      "turn_id": "turn_001",
      "role": "assistant",
      "content": "The answer is 4."
    }
  ]
}
```

## Server-Sent Events (SSE)

Connect to the SSE endpoint to receive real-time streaming:

```bash
curl http://localhost:7777/sessions/sess_abc123/events \
  -H "Authorization: Bearer YOUR_TOKEN"
```

The connection stays open and receives events as they happen:

```
event: token
data: {"text": "The"}

event: token
data: {"text": " answer"}

event: token
data: {"text": " is"}

event: token
data: {"text": " 4"}

event: tool_call_start
data: {"id": "tool_001", "name": "shell"}

event: tool_call_end
data: {"id": "tool_001", "result": {"output": "..."}, "is_error": false}

event: done
data: {"usage": {"input_tokens": 45, "output_tokens": 12}, "cost_usd": 0.0012}
```

### Event Types

| Event | Payload | Description |
|---|---|---|
| `token` | `{"text": string}` | A single token from the model |
| `tool_call_start` | `{"id": string, "name": string}` | Tool call started |
| `tool_call_end` | `{"id": string, "result": object, "is_error": bool}` | Tool call result |
| `done` | `{"usage": {...}, "cost_usd": float}` | Turn complete |
| `error` | `{"message": string}` | Error occurred |

### Replaying Events

The SSE endpoint replays all events from the session start, allowing clients to connect late or reconstruct the conversation:

```bash
# Connect after the conversation started
curl http://localhost:7777/sessions/sess_abc123/events?from=turn_003
```

Only events from `turn_003` onward are sent.

## Authentication

The daemon supports bearer token authentication. When `HONE_AUTH_TOKEN` is set, every request except `/health`, `/openapi.json` and the web UI's files under `/ui` must include it:

```bash
curl -H "Authorization: Bearer your-token" http://localhost:7777/sessions
```

Without the header or with an incorrect token:

```
HTTP/1.1 401 Unauthorized
{"error":"Unauthorized"}
```

## Host Names

`honed` answers only to host names it knows, so that a web page can't reach it through DNS rebinding: a page whose domain is switched to `127.0.0.1` sends its own domain in `Host`. Always allowed:

- `localhost` and names ending in `.localhost`;
- any IP address, such as `127.0.0.1`, `192.168.1.5` or `[::1]`;
- the `HONE_BIND` value when it is a name, and `bore.pub` when the `bore` CLI is installed.

Add other names with `HONE_ALLOWED_HOSTS`, comma-separated. `*.example.com` allows its subdomains, and `*` turns the check off (not recommended). Use a wildcard only over a domain where no one else can create names. `*.ts.net` is fine. `*.duckdns.org` is not: anyone can create a name under it, point it at `127.0.0.1` and reach `honed` again.

```bash
# a LAN name and a reverse proxy's public name
HONE_ALLOWED_HOSTS=studio.local,hone.example.com HONE_AUTH_TOKEN=… honed 7777
```

At start, `honed` prints the names it answers to. A request for any other name gets this:

```
HTTP/1.1 403 Forbidden
{"error":"Host not allowed: other.example. To reach honed by this name, add it to HONE_ALLOWED_HOSTS (comma-separated) and restart honed."}
```

The check reads only `Host`, never `X-Forwarded-Host`. A reverse proxy that rewrites `Host` to `127.0.0.1` needs no entry, and one that passes the client's `Host` through needs its public name listed. Tailscale Serve passes it through. Distributed workers and `hone --distributed` that reach a coordinator by name need that name in the coordinator's `HONE_ALLOWED_HOSTS`.

## Tunnel Support for Remote Access

`honed` has no tunnel options (there is no `--enable-tunnel` or `--tunnel-provider`), and the `hone` CLI can't connect to a daemon, local or remote. Two things exist:

- `POST /tunnel` with `{"local_port": 7777}` (plus `GET` and `DELETE`; the web UI's settings drawer uses them) starts a `bore` tunnel to `bore.pub` when the `bore` CLI is on the daemon's `PATH`, and returns its plain-HTTP `http://bore.pub:<port>` URL. Without `bore` it returns a placeholder URL that doesn't work.
- Any tunnel you run yourself, for example `ngrok http 7777 --host-header=rewrite` next to `HONE_AUTH_TOKEN=… honed 7777`. Without `--host-header=rewrite`, ngrok passes on its public name, so list that name in `HONE_ALLOWED_HOSTS` (see [Host Names](#host-names)).

Clients then use the public URL from the desktop app (URL and token) or the HTTP API (`Authorization: Bearer <token>`).

> [!WARNING]
> A bore tunnel is public, plain HTTP. Never open one to a daemon without `HONE_AUTH_TOKEN`: anyone could run the agent. With a token, the token is sent unencrypted, so prefer an HTTPS tunnel (ngrok) or `ssh -L`. The web UI's tunnel button always tunnels port 3117, whatever port `honed` listens on.

## Health Checks

Check daemon and provider health:

```bash
curl http://localhost:7777/health
```

Response:

```json
{
  "status": "healthy",
  "version": "0.1.0",
  "uptime_secs": 3600,
  "sessions_active": 2
}
```

Check provider health:

```bash
curl http://localhost:7777/providers/health \
  -H "Authorization: Bearer YOUR_TOKEN"
```

Response:

```json
{
  "providers": [
    {
      "id": "anthropic:claude-opus-4-5",
      "status": "healthy",
      "latency_ms": 42,
      "last_checked": "2026-04-05T14:30:00Z"
    },
    {
      "id": "ollama:llama2",
      "status": "healthy",
      "latency_ms": 1250
    },
    {
      "id": "openai:gpt-4o",
      "status": "rate_limited",
      "retry_after_secs": 60
    }
  ]
}
```

## Web PWA

Hone includes a web-based UI (Progressive Web App) that connects to the daemon:

```bash
# Daemon starts on port 7777
HONE_BIND=127.0.0.1 honed 7777

# Open browser to localhost
# The PWA is served by the daemon at /ui (build it in first: make webui, then rebuild honed)
open http://localhost:7777/ui
```

Without that build step, `GET /` serves a simpler built-in chat page, on a daemon without `HONE_AUTH_TOKEN` (with a token, a browser gets 401).

The web UI provides:
- Session management
- Real-time chat interface
- Cost tracking
- Session history
- Markdown rendering

## Persistent Sessions with SQLite

By default, `honed` persists sessions in SQLite at `~/.local/share/hone/sessions.db` (created if absent). To use another file, set `HONE_SESSION_DB`:

```bash
HONE_BIND=127.0.0.1 HONE_SESSION_DB=/srv/hone/sessions.db honed
```

There is no `[storage]` setting in `config.toml`. With persistence on (the default):
- New sessions are persisted immediately
- Sessions survive daemon restarts
- Session history is queryable via the API

To keep sessions in memory only, set `HONE_EPHEMERAL` (any value, even `0`, turns it on); they are then lost when the daemon stops. If the default file can't be opened, `honed` logs a warning (at warn level) and falls back to memory.

---

## Real Bore Tunnel

Hone can automatically use the [Bore](https://github.com/ekzhang/bore) CLI for reverse tunneling. Bore is simpler and lighter-weight than Cloudflare Tunnel or Ngrok.

Install Bore:

```bash
cargo install bore-cli
```

Run the daemon — it auto-detects Bore on PATH:

```bash
export HONE_AUTH_TOKEN="$(openssl rand -hex 32)"   # never tunnel a daemon without one
honed 7777
```

At startup the daemon only detects `bore` on PATH; it doesn't start a tunnel or print a URL. The tunnel starts when a client calls `POST /tunnel` with `{"local_port": 7777}`, which spawns `bore local 7777 --to bore.pub` and returns the URL, `http://bore.pub:<port>` (plain HTTP; see the warning under [Tunnel Support](#tunnel-support-for-remote-access)):

```bash
curl -X POST http://127.0.0.1:7777/tunnel \
  -H "Authorization: Bearer $HONE_AUTH_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"local_port": 7777}'
```

If `bore` is not on PATH, the daemon falls back to `MockTunnelManager`: `POST /tunnel` returns a placeholder URL that doesn't work. No error is thrown — tunneling is optional.

---

## Graceful Shutdown

The daemon handles `SIGINT` and `SIGTERM` gracefully, draining in-flight requests before exiting:

```bash
# Start daemon
HONE_BIND=127.0.0.1 honed

# In another terminal, send signal
kill -TERM <pid>
```

The daemon will:
1. Stop accepting new requests
2. Wait for in-flight requests to complete (with timeout)
3. Close all active SSE connections gracefully
4. Flush session data to disk (if persisted)
5. Exit cleanly

This ensures clients receive complete responses and no data is lost mid-operation.

---

## Rate Limiting

All endpoints are rate-limited at **100 requests per minute per client** (identified by `X-Forwarded-For` or source IP). Clients exceeding the limit receive `429 Too Many Requests`.

To configure rate limiting when embedding the server in your own application:

```rust
use hone_server::AppState;

let state = AppState::default()
    .with_rate_limiter(100, std::time::Duration::from_secs(60));
```

---

## Collaborative Sessions

The daemon supports multiple users working in the same session (experimental).

#### Join Session

```bash
curl -X POST http://localhost:7777/sessions/sess_abc123/join \
  -H "Authorization: Bearer YOUR_TOKEN" \
  -d '{"user_id": "user_123", "name": "Alice"}'
```

#### Leave Session

```bash
curl -X POST http://localhost:7777/sessions/sess_abc123/leave \
  -H "Authorization: Bearer YOUR_TOKEN" \
  -d '{"user_id": "user_123"}'
```

Collaborators see each other's prompts and the agent's responses in real-time via SSE. Useful for pair programming, code reviews, and team problem-solving.

## Daemon Configuration

`honed` has no config-file option (there is no `--config`) and doesn't apply a `[server]` table. Its settings are the port argument and environment variables: `HONE_BIND`, `HONE_AUTH_TOKEN`, `HONE_ALLOWED_HOSTS`, `HONE_SESSION_DB` and the others in [Environment variables](../configuration.md#environment-variables) (`honed --help` lists only some of them). From the `~/.config/hone/config.toml` of the user it runs as, it reads `[pricing]`, `default_model` and `[providers.*]` (see [which model `honed` runs](../configuration.md#honed-models)).

```bash
export ANTHROPIC_API_KEY="sk-ant-..."
export HONE_AUTH_TOKEN="$(openssl rand -hex 32)"
honed 7777
```

## Running Multiple Daemons

You don't need one daemon per model: `honed` has no `--model` option, and the `hone` CLI can't send work to a daemon. Each `POST /run` request names its model in the `model` field of its JSON body (default `anthropic:claude-sonnet-4-6`). `/run` always calls the Anthropic API, so pick an Anthropic model. An id without a provider prefix, such as `claude-opus-4-5`, is taken as an Anthropic id: the run is priced, and its spend recorded, under `anthropic:claude-opus-4-5`:

```bash
curl -N -X POST http://localhost:7777/run \
  -H "Authorization: Bearer $HONE_AUTH_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"prompt": "Analyze this complex code", "model": "claude-opus-4-5"}'
```

To run several daemons anyway, give each its own port: `honed 7777`, `honed 7778`.

## Systemd Service

Run the daemon as a system service (Linux):

```ini
# /etc/systemd/system/honed.service
[Unit]
Description=Hone Agent Daemon
After=network.target

[Service]
Type=simple
User=hone
# /etc/hone/honed.env holds HONE_AUTH_TOKEN=… and ANTHROPIC_API_KEY=…
EnvironmentFile=/etc/hone/honed.env
ExecStart=/usr/local/bin/honed 7777
Restart=on-failure
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=multi-user.target
```

Enable and start:

```bash
sudo systemctl enable honed
sudo systemctl start honed
sudo systemctl status honed
```

View logs:

```bash
sudo journalctl -u honed -f
```

## Next Steps

- **Getting started:** See [Getting Started](getting-started.md) to run your first session.
- **Providers:** Configure remote providers in [Providers Guide](providers.md).
- **Tools:** Use remote tools via [Tools Guide](tools-and-mcp.md).
- **Security:** Secure your daemon in [Security Guide](security.md).
