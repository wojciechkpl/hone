# Hone on Your Phone (Web UI over Tailscale)

Use Hone from an iPhone or an Android phone. The phone opens the web UI that `honed`
serves, installed on the home screen like an app. The agent itself runs on a computer you
keep on: the phone sends prompts, shows the stream, and lets you approve steps and read
the files the agent touched. iOS doesn't let an app start the agent's shell commands or
MCP servers, so the work always happens on the computer.

[Tailscale](https://tailscale.com) carries the traffic. Only devices on your tailnet can
reach `honed`, and Tailscale Serve gives it an HTTPS address, which the web UI needs in
order to install on the home screen.

```mermaid
%%{init: {"themeVariables": {"fontSize": "13px"}, "flowchart": {"nodeSpacing": 25, "rankSpacing": 30, "padding": 8}, "sequence": {"actorMargin": 30, "messageMargin": 25, "boxMargin": 6}, "gantt": {"barHeight": 16, "barGap": 3}}}%%
flowchart LR
  subgraph phone["Phone"]
    P["Hone on the home screen"]
  end
  subgraph host["Always-on computer"]
    TS["tailscale serve<br/>https://host.tailnet.ts.net"] --> H["honed<br/>127.0.0.1:3117"]
  end
  P -- "HTTPS over the tailnet" --> TS
  H --> M[("model")]
```

## What you need

- **The computer:** one that stays on. A laptop that sleeps takes `honed` down with it.
  It needs Hone built from source, Node.js for the web UI build, and Tailscale.
- **The phone:** the Tailscale app, signed in to the same tailnet, and a current browser:
  iOS 16 or later (Safari 16), or a current Chrome on Android. Older Safari versions block
  the styles and the syntax highlighting the web UI needs.
- **A model `honed` can use.** `honed` runs the `default_model` in your
  `~/.config/hone/config.toml`, through the provider set up there, as `hone` does. With no
  `default_model` it uses `anthropic:claude-sonnet-4-6`.
  - An Ollama model needs no key, only Ollama reachable at `[providers.ollama] base_url`
    (default `http://localhost:11434`).
  - An Anthropic model needs `ANTHROPIC_API_KEY` in `honed`'s environment.
  - An OpenAI-compatible model needs `OPENAI_API_KEY`, or the variable that `api_key_env` names.

  `honed` reads only that user file, never a project's `.hone/config.toml`. Without a model
  it can reach, the web UI still loads, but every prompt fails. If the model's server has a
  smaller context window than Hone assumes, start `honed` with `HONE_CONTEXT_WINDOW` set, as
  for `hone` (see [Local Model on Another Machine](local-model-remote-gpu.md)).

## 1. Build `honed` with the web UI inside

```bash
make webui                      # builds apps/webui into apps/webui/dist
cargo build --release -p honed  # embeds that build into the binary
```

Rebuild `honed` after every `make webui`; the release binary carries its own copy of the
web UI.

## 2. Make a token

```bash
mkdir -p ~/.config/hone
(umask 077 && openssl rand -hex 32 > ~/.config/hone/honed-token)
```

The parentheses keep `umask 077` to that one command, so only you can read the file.

Always set a token, even though `honed` listens only on the computer itself. Any program
on that computer can reach it, and Tailscale Serve passes on requests from every device on
the tailnet. The token stops them from starting runs, which have shell access.

## 3. Start `honed`

```bash
HONE_AUTH_TOKEN="$(cat ~/.config/hone/honed-token)" \
HONE_BIND=127.0.0.1 \
HONE_ALLOWED_HOSTS=<host>.<tailnet>.ts.net \
ANTHROPIC_API_KEY="$(cat ~/.config/hone/anthropic-key)" \
./target/release/honed 3117
```

`HONE_ALLOWED_HOSTS` is the machine's name on the tailnet: the `https://…` address that
`tailscale serve status` prints in step 4, without `https://`. Tailscale Serve passes on
the name the phone used. `honed` answers only to `localhost`, IP addresses and the names
in `HONE_ALLOWED_HOSTS`, which stops a web page from reaching it through DNS rebinding. If
you don't know the name yet, leave the line out. The phone will then show
`Host not allowed: <name>`; add that name and restart `honed`. At start, `honed` prints the
names it answers to, for example
`honed: answering to localhost, IP addresses and mac.tail1234.ts.net`.

Leave out the `ANTHROPIC_API_KEY` line if your `default_model` is an Ollama model. When
`config.toml` sets a model, `honed` prints it at start, for example
`honed: default model ollama:qwen2.5-coder:14b (from /Users/you/.config/hone/config.toml)`.

Keep the Anthropic key in a file only you can read, rather than typing it into the
command, where it would end up in your shell history. Copy the key, then on a Mac:

```bash
(umask 077 && pbpaste > ~/.config/hone/anthropic-key)
```

On Linux, run `(umask 077 && cat > ~/.config/hone/anthropic-key)`, paste the key, press
Enter, then Ctrl-D.

`HONE_BIND=127.0.0.1` keeps `honed` off the network; Tailscale Serve reaches it locally.
Keep it running under `tmux`, `launchd` or `systemd`.

## 4. Give it an HTTPS address on the tailnet

```bash
tailscale serve --bg 3117
tailscale serve status          # prints the https://… address
```

The first run may ask you to turn on HTTPS certificates for the tailnet; follow the link
it prints. Use `tailscale serve`, never `tailscale funnel`: Funnel puts the address on the
public internet.

## 5. Install it on the phone

Open `https://<host>.<tailnet>.ts.net/ui/` on the phone, with Tailscale connected.

1. A banner says **This daemon needs a token**. Tap **Open Settings**, paste the token into
   **Daemon token**, and close Settings. The banner goes away.
2. Add it to the home screen:
   - **iPhone (Safari):** Share → **Add to Home Screen**.
   - **Android (Chrome):** menu ⋮ → **Install app** or **Add to Home screen**.

The token is stored in that browser only. Each phone, and each browser, needs it once.

## 6. Check it works

- The top bar shows **daemon ok**.
- The agent list opens.
- A short prompt streams an answer.
- With **step** on, a tool call waits for your **Approve** or **Deny**.
- Opening **preview** and tapping a file shows it with syntax highlighting.

## Limits

- The phone suspends the web app in the background. A run keeps going on `honed`; open
  the app again to see where it is. There are no push notifications.
- Everything behind Tailscale Serve reaches `honed` from `127.0.0.1`, so all your devices
  share one rate-limit bucket of 100 requests a minute.

## Troubleshooting

| What you see | Likely cause |
| --- | --- |
| **This daemon needs a token** after pasting one | The token in Settings doesn't match `HONE_AUTH_TOKEN`; paste it again, without spaces or line breaks. |
| Lists stay empty for a minute, on every device | The shared rate limit was hit; wait a minute. |
| **daemon down** | `honed` isn't running, or `tailscale serve status` shows nothing. |
| The page doesn't load at all | Tailscale isn't connected on the phone, or the address lacks `/ui/`. |
| `{"error":"Host not allowed: …"}` instead of the page | The name isn't in `HONE_ALLOWED_HOSTS`. Add the name shown, without `https://` or a port, then restart `honed`. |
| **daemon down** in the installed app, and lists showing `→ 403`, while `honed` is running | Same cause: the app loads from its cache, so the message doesn't show. Check that `honed` was started with `HONE_ALLOWED_HOSTS` set to the `ts.net` name. It prints the names at start. |
| No "Install app" on Android | The page isn't on HTTPS; use the `ts.net` address, not the machine's IP. |
| Every prompt fails | `honed` can't reach its model. Check the lines it printed at start. `honed: default model` names the model; with no such line it runs `anthropic:claude-sonnet-4-6`. A `needs ANTHROPIC_API_KEY` (or `OPENAI_API_KEY`) warning means the key isn't in `honed`'s environment. An Anthropic or OpenAI model needs its key in `honed`'s environment. An Ollama model needs Ollama running at `[providers.ollama] base_url`. See [What you need](#what-you-need). |
