import { Show, createSignal, onMount, type Component } from "solid-js";
import { TopBar, type Theme } from "./components/TopBar";
import { StatusBar } from "./components/StatusBar";
import { ChatPanel } from "./components/ChatPanel";
import { ApprovalModal } from "./components/ApprovalModal";
import { FilePreviewPanel } from "./components/FilePreviewPanel";
import { SplitGutter } from "./components/SplitGutter";
import { SettingsPanel } from "./components/SettingsPanel";
import { WorkflowsPanel } from "./components/WorkflowsPanel";
import { UNAUTHORIZED_MESSAGE, getJson, unauthorized, type DaemonHealth } from "./lib/api";
import { resetCost } from "./lib/cost";
import { ensureSession, useActiveSession } from "./lib/session";
import { usePreviewOpen, useSplitRatio } from "./lib/preview";
import { setSettingsOpen } from "./lib/settings";
import { setPendingWorkflowRun, setWorkflowsOpen } from "./lib/workflows";

const THEMES: Theme[] = ["crimson", "chalk", "neon", "minimal"];

export const App: Component = () => {
  const [healthy, setHealthy] = createSignal<boolean | null>(null);
  const [theme, setTheme] = createSignal<Theme>("crimson");
  const active = useActiveSession();
  const previewOpen = usePreviewOpen();
  const splitRatio = useSplitRatio();
  let mainEl: HTMLElement | null = null;

  function applyTheme(next: Theme) {
    document.documentElement.setAttribute("data-theme", next);
    setTheme(next);
  }

  function cycleTheme() {
    const cur = theme();
    const idx = THEMES.indexOf(cur);
    const next = THEMES[(idx + 1) % THEMES.length] ?? "crimson";
    applyTheme(next);
  }

  async function probeHealth() {
    try {
      await getJson<DaemonHealth>("/health");
      setHealthy(true);
    } catch {
      setHealthy(false);
    }
  }

  onMount(async () => {
    void probeHealth();
    // Make sure we always have a current session so the chat panel
    // has somewhere to persist.
    await ensureSession(active());
  });

  function setThemeByName(name: string): boolean {
    const lower = name.toLowerCase() as Theme;
    if ((THEMES as string[]).includes(lower)) {
      applyTheme(lower);
      return true;
    }
    return false;
  }

  return (
    <>
      <Show when={unauthorized()}>
        <div
          role="alert"
          style={{
            "grid-area": "banner",
            display: "flex",
            "align-items": "center",
            "justify-content": "space-between",
            gap: "12px",
            padding: "8px 14px",
            background: "var(--surface-raised)",
            color: "var(--text-primary)",
            "border-bottom": "1px solid var(--surface-border)",
          }}
        >
          <span>{UNAUTHORIZED_MESSAGE}</span>
          <button onClick={() => setSettingsOpen(true)}>Open Settings</button>
        </div>
      </Show>
      <TopBar
        theme={theme()}
        onCycleTheme={cycleTheme}
        healthy={healthy()}
        onRefreshHealth={probeHealth}
        onSwitchSession={() => {
          // ChatPanel reacts to the active-session signal via
          // createEffect — nothing else to do here.
        }}
      />
      <main
        ref={(el) => {
          mainEl = el;
        }}
        style={{
          "grid-area": "main",
          display: "grid",
          // When the preview pane is open we have THREE tracks:
          // chat | gutter (6px) | preview. The chat-vs-preview ratio
          // comes from the persisted splitRatio signal.
          "grid-template-columns": previewOpen()
            ? `${(splitRatio() * 100).toFixed(2)}fr 6px ${((1 - splitRatio()) * 100).toFixed(2)}fr`
            : "1fr",
          "min-height": 0,
        }}
      >
        <ChatPanel
          onSlashCommand={(cmd, arg) => handleSlashCommand(cmd, arg, { setThemeByName })}
        />
        <Show when={previewOpen()}>
          <SplitGutter containerRef={() => mainEl} />
          <FilePreviewPanel />
        </Show>
      </main>
      <StatusBar />
      <ApprovalModal />
      <SettingsPanel theme={theme()} onPickTheme={applyTheme} />
      <WorkflowsPanel onRun={(prompt) => setPendingWorkflowRun(prompt)} />
    </>
  );
};

function handleSlashCommand(
  cmd: string,
  arg: string,
  ctx: { setThemeByName: (name: string) => boolean },
): { ok: boolean; reply?: string } {
  switch (cmd) {
    case "/theme":
      if (!arg) {
        return { ok: false, reply: `usage: /theme <crimson|chalk|neon|minimal>` };
      }
      return ctx.setThemeByName(arg)
        ? { ok: true, reply: `theme set to ${arg}` }
        : { ok: false, reply: `unknown theme: ${arg}` };
    case "/clear":
      resetCost();
      return { ok: true, reply: "cost meter cleared" };
    case "/settings":
      setSettingsOpen(true);
      return { ok: true, reply: "settings opened" };
    case "/workflows":
      setWorkflowsOpen(true);
      return { ok: true, reply: "workflows opened" };
    case "/help":
      return {
        ok: true,
        reply:
          "available: /plan <prompt>, /workflows, /theme <name>, /settings, /clear (reset cost meter), /help",
      };
    default:
      return { ok: false, reply: `unknown command: ${cmd}` };
  }
}
