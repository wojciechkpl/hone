# Hone Tutorials

Welcome to the Hone tutorial documentation. These guides will help you get started, configure providers, integrate tools, and deploy Hone securely.

## Quick Start

Start here if you're new to Hone:

1. [Getting Started](getting-started.md) — Install, build, and run your first session (20 min)
2. [Providers](providers.md) — Configure model providers and switch between them (15 min)

## Complete Guides

### For Users

- **[Getting Started](getting-started.md)** — Prerequisites, building from source, first interactive session, one-shot mode, understanding output (token streaming, tool calls, cost tracking)

- **[Providers](providers.md)** — Configuring Anthropic API, OpenAI (and custom endpoints like DeepSeek, OpenRouter, Qwen), Ollama (local), CLI pass-through tools, ACP, hot-swapping providers, fallback chains, model routing rules, pricing tables, cost tracking, health checks, custom timeouts

- **[Local Model on Another Machine](local-model-remote-gpu.md)** — Hone on a laptop with the model on a GPU machine: picking a model with tool support, where Ollama listens, context length (`OLLAMA_CONTEXT_LENGTH`, `HONE_CONTEXT_WINDOW`), the SSH tunnel, `config.toml`, troubleshooting

- **[Hone on Your Phone](hone-on-your-phone.md)** — the web UI installed on an iPhone or Android home screen, reaching `honed` on an always-on computer through Tailscale Serve: building `honed` with the web UI, the token, `tailscale serve`, installing, limits, troubleshooting

- **[Tools and MCP](tools-and-mcp.md)** — Layer architecture (L0–L3), native tools (file, shell, git, LSP, semantic index), MCP integration (JSON-RPC, external tools), Code Mode (agent-generated orchestration), skills (HONE.md conventions), tool registry and dispatch, writing custom tools

- **[Recipes](recipes.md)** — YAML recipe system, recipe format with annotations, conditional steps, TDD hook (test_cmd), running the built-in recipes (runs never pause), recipe output, writing and sharing recipes

- **[Orchestration GUI](orchestration-gui.md)** — `/plan` plan-preview gate (TUI + web UI), `/budget` and `/permit` per-run governance, `/workflows` saved-recipe drawer, the `POST /orchestrate?dry_run=true` and `POST /recipes` daemon endpoints. Pairs with the [research doc](../research/gui-for-non-cli-users-2026-05.md) and [TDD plan](../plans/orchestration-gui-tdd-2026-05.md).

- **[ACP: Bidirectional Tool Dispatch](acp.md)** — ACP providers (`claude --acp`, `gemini --acp`; library-only, not selectable from `hone` yet), the full lifecycle (initialize → schema announce → tool_call → toolResult → continuation → done), running the integration suite, schema authoring tips, cancellation semantics, troubleshooting

- **[TUI Keybindings and Themes](tui-keybindings-and-themes.md)** — Layout overview, every keybinding, the command palette, autocomplete with descriptions, switching themes (`crimson`, `neon`, `chalk`, `minimal`), `~/.config/hone/theme.toml` overrides, accessibility flags (`HONE_NO_COLOR`, `HONE_REDUCED_MOTION`, `HONE_ASCII_ONLY`), vim-style bindings, mouse selection

- **[Agent Rail](agent-rail.md)** — `Ctrl+R` toggle, four observability sections (FILES / AGENTS / CONTEXT / MEMORY), status glyphs, NO_COLOR fallback, data flow from `AgentEvent` to `TurnLedger` to widget, recorded vhs demo, troubleshooting empty sections

- **[TDD with Hone](tdd-with-hone.md)** — `/tdd` watcher (auto-detected test commands, status badges, fix-on-failure flow), `tdd-feature` recipe (full Red-Green-Refactor automation), `bug-fix` recipe (regression-first), separating test author from implementer via `@`-agents, fast inner loops (single-crate, `cargo nextest`), CI integration

- **[Debugging and Troubleshooting](debugging.md)** — first checks, provider issues (API keys, rate limits, model not found, hot-swap), tool dispatch (no calls, timeouts, ACP-specific failures), TUI issues (size, theme, mouse), sessions and state (memory, daemon crash), sandbox failures, recipes/TDD pitfalls, logging and observability, bug reports

- **[Memory and Pass-Through Caching](memory.md)** — the five layers (persistent store, HONE.md, context injection, Anthropic prompt-cache pass-through, local LRU), inspecting recalls in the TUI (`Ctrl+M`), `--ephemeral` mode, deleting memories, optional `EncryptedStore` (AES-256-GCM + Argon2id), Anthropic `cache_control` markers, debugging surprising recalls. Pairs with [`../architecture/memory.md`](../architecture/memory.md) for the design reference.

### For Operators

- **[Server and Remote](server-and-remote.md)** — Starting the daemon (`honed`), REST API overview (sessions, turns, SSE events), real-time streaming with Server-Sent Events, tunnel support (Cloudflare, Ngrok), authentication (bearer tokens), collaborative sessions, health checks, running multiple daemons, systemd integration

- **[Security](security.md)** — Hardened sandbox architecture (Seatbelt on macOS, Landlock on Linux, seccomp on containers), path traversal prevention, shell command classification, SandboxPolicy (file/network restrictions), network deny-by-default, RBAC roles and policies, audit logging, memory encryption (AES-256-GCM with Argon2id), ephemeral mode, threat model, best practices, troubleshooting

## Learning Paths

### Path 1: Interactive Agent (30 min)

1. [Getting Started](getting-started.md) — Set up and run first session
2. [Providers](providers.md) — Switch between models

You can now use Hone interactively to ask questions, analyze code, and run shell commands.

### Path 2: Automated Workflows (45 min)

1. [Getting Started](getting-started.md) — Set up
2. [Recipes](recipes.md) — Define multi-step workflows
3. [Tools and MCP](tools-and-mcp.md) — Extend with custom tools

You can now automate complex tasks via YAML recipes.

### Path 3: Team Deployment (60 min)

1. [Getting Started](getting-started.md) — Set up
2. [Server and Remote](server-and-remote.md) — Run the daemon
3. [Security](security.md) — Configure sandboxes, RBAC, memory encryption, and audit logging
4. [Providers](providers.md) — Set up cost tracking, fallback chains, and custom endpoints
5. [Configuration](../configuration.md) — Fine-tune context optimization and budgets

You can now deploy Hone as a multi-user HTTP service with audit logging, access control, and encrypted memory.

### Path 4: Custom Integration (90 min)

1. [Getting Started](getting-started.md) — Set up
2. [Tools and MCP](tools-and-mcp.md) — Integrate external tools
3. [Providers](providers.md) — Hot-swap providers based on task type
4. [Server and Remote](server-and-remote.md) — Expose via HTTP API

You can now build custom applications on top of Hone.

## Typical Use Cases

### Use Case: Code Review

Start with [Getting Started](getting-started.md), then use the built-in `code-review` recipe ([Recipes](recipes.md)) to automate the review process. It runs six steps: overview, correctness, security, performance, tests and report.

```bash
hone --recipe code-review
```

`--recipe` runs built-in recipes by name only, so a recipe file such as `code-review.yaml` can't be run this way yet.

### Use Case: Semantic Code Search

Start with [Getting Started](getting-started.md), then use [Tools and MCP](tools-and-mcp.md) to access the semantic index:

```bash
hone "Find functions that handle authentication"
```

The agent calls the `semantic_search` tool (Layer 2 native) to search by meaning.

### Use Case: Multi-User Team Workspace

Start with [Server and Remote](server-and-remote.md). There are no per-user roles: every client uses the daemon's one `HONE_AUTH_TOKEN`.

```bash
# honed has no config-file option; its settings are environment variables (docs/configuration.md)
export HONE_AUTH_TOKEN="$(openssl rand -hex 32)"
honed 7777
```

Multiple users can now create sessions through the REST API or the desktop app (the web UI sends no token, so it can't use this daemon). Each client keeps its own conversation; `POST /run` is stateless.

### Use Case: Custom Tool Integration

Start with [Tools and MCP](tools-and-mcp.md) to write an MCP server:

```bash
# Your custom MCP server
python3 my-mcp-server.py
```

Then add it to `~/.config/hone/mcp.json` (or `.hone/mcp.json` in the directory you run Hone from, once that folder is listed in `[mcp] trusted_projects` in `~/.config/hone/config.toml`). The servers themselves aren't configured in `config.toml`:

```json
{
  "mcpServers": {
    "custom": {
      "command": "python3",
      "args": ["/path/to/my-mcp-server.py"]
    }
  }
}
```

The agent can now call your custom tools. See [MCP servers](../configuration.md#mcp-servers) for the other fields.

## File Structure

All tutorials live in this directory (`docs/tutorials/`):

```
docs/
├── tutorials/
│   ├── README.md                          # This file (overview & learning paths)
│   ├── getting-started.md                 # Installation & first session
│   ├── providers.md                       # Model providers & hot-swapping
│   ├── local-model-remote-gpu.md          # Ollama on a GPU machine over SSH
│   ├── acp.md                             # ACP bidirectional tool dispatch
│   ├── tools-and-mcp.md                   # Tool system & integrations
│   ├── recipes.md                         # YAML recipes & automation
│   ├── tdd-with-hone.md                   # /tdd watcher + tdd-feature recipe
│   ├── tui-keybindings-and-themes.md      # TUI bindings, themes, accessibility
│   ├── agent-rail.md                      # Per-turn observability sidebar (Ctrl+R)
│   ├── debugging.md                       # Symptom-driven troubleshooting
│   ├── memory.md                          # Memory layers & pass-through caching
│   ├── server-and-remote.md               # Daemon & HTTP API
│   └── security.md                        # Sandboxing & audit logging
├── architecture.md                        # System design (read after tutorials)
├── implementation-plan.md                 # Build phases (for contributors)
└── ...
```

## Related Documentation

- **[Architecture](../architecture.md)** — System design, crate structure, data flows, trait definitions. Read after tutorials to understand how Hone works internally.
- **[Implementation Plan](../implementation-plan.md)** — For contributors: TDD workflow, crate build sequence, test strategy, CI/CD pipeline.

## Quick Reference

### Commands

```bash
# Interactive session
hone

# One-shot command
hone "List files in src/"

# Run a built-in recipe (hone --list-recipes shows the names)
hone --recipe code-review

# Switch model
hone --model ollama:llama2

# Set budget limit: [budget] session_limit_usd = 10.00 in ~/.config/hone/config.toml,
# or /budget 10 in the TUI

# Run daemon (loopback only; set HONE_AUTH_TOKEN to listen on other interfaces)
HONE_BIND=127.0.0.1 honed 7777

# Use the daemon: web UI at http://127.0.0.1:7777/ui, the desktop app, or the HTTP API
# (the hone CLI doesn't connect to a daemon)
curl -N -X POST http://127.0.0.1:7777/run -H 'Content-Type: application/json' -d '{"prompt": "List files in src/"}'
```

### Configuration

```bash
# Config location
~/.config/hone/config.toml

# Edit
$EDITOR ~/.config/hone/config.toml
```

### Session Management

```bash
# List sessions (daemon only)
curl http://localhost:7777/sessions

# Get session info
curl http://localhost:7777/sessions/sess_abc123

# Delete session
curl -X DELETE http://localhost:7777/sessions/sess_abc123

# Stream events (SSE)
curl http://localhost:7777/sessions/sess_abc123/events
```

## Troubleshooting

### Can't find Hone after building

```bash
# Make sure you added to PATH
export PATH="$PWD/target/release:$PATH"
hone --version
```

### API key not found

```bash
export ANTHROPIC_API_KEY="sk-ant-..."
hone
```

Or run `hone configure`, which saves the key in `~/.config/hone/config.toml` (in plain text). It replaces the whole file with just a `[provider]` table, so anything else in it, such as `[providers.*]`, `fallback_models`, `[[routing]]` and `[pricing]`, is lost.

### Sandbox error on macOS

This is rare. See [Security Guide](security.md) troubleshooting section.

### Out of memory

The conversation history is too long. Clear the session:

```
/clear
```

## Support

- **Bug reports:** https://github.com/wojciechkpl/hone/issues
- **Documentation issues:** https://github.com/wojciechkpl/hone/issues/new?labels=docs

## License

All Hone documentation is licensed under the Creative Commons Attribution 4.0 International License (CC-BY-4.0). See LICENSE for details.
