// Persistent app-level settings — drawer state + user preferences.
//
// Theme is owned by App (it has to apply on mount before paint), so
// it lives separately. Everything else that surfaces in the
// SettingsPanel goes through here.

import { createSignal, type Accessor } from "solid-js";

const STORAGE_KEY = "hone-webui:settings";

export type FontSize = "small" | "medium" | "large";
export const FONT_SIZES: FontSize[] = ["small", "medium", "large"];

const FONT_PX: Record<FontSize, number> = {
  small: 13,
  medium: 14, // matches the base.css default
  large: 16,
};

export type Settings = {
  fontSize: FontSize;
  /** Bearer token for honed when it runs with HONE_AUTH_TOKEN.
   * Empty string = send no authorization header. */
  token: string;
};

const DEFAULT: Settings = {
  fontSize: "medium",
  token: "",
};

const [settings, setSettings] = createSignal<Settings>(load());
export const useSettings = () => settings;

/** How long the token must stay unchanged before the epoch is raised. */
export const TOKEN_SETTLE_MS = 400;
/** Trimmed token at the last epoch raise (initially the stored one). */
let baseline = settings().token.trim();
let settleTimer: ReturnType<typeof setTimeout> | null = null;

const [epoch, setEpoch] = createSignal(0);
/** Goes up each time the effective (trimmed) token changes. */
export const tokenEpoch: Accessor<number> = epoch;

function load(): Settings {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT;
    const parsed = JSON.parse(raw) as Partial<Settings>;
    return {
      fontSize: FONT_SIZES.includes(parsed.fontSize as FontSize)
        ? (parsed.fontSize as FontSize)
        : DEFAULT.fontSize,
      token: typeof parsed.token === "string" ? parsed.token : DEFAULT.token,
    };
  } catch {
    return DEFAULT;
  }
}

function save(next: Settings): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    /* private mode etc. */
  }
}

export function update(patch: Partial<Settings>): void {
  const next = { ...settings(), ...patch };
  setSettings(next);
  save(next);
  applyToDocument(next);
  // Every keystroke in the token field lands here; the epoch (which
  // reloads resources) waits until typing stops. Raised after the
  // settings are applied so reactions see the new token.
  if (patch.token !== undefined) {
    if (settleTimer !== null) clearTimeout(settleTimer);
    settleTimer = setTimeout(settleToken, TOKEN_SETTLE_MS);
  }
}

function settleToken(): void {
  settleTimer = null;
  const current = settings().token.trim();
  if (current !== baseline) {
    baseline = current;
    setEpoch(epoch() + 1);
  }
}

/** Mutate document-level styles to match the active settings. Called
 * once at boot from main.tsx + on every update. */
export function applyToDocument(s: Settings): void {
  if (typeof document === "undefined") return;
  document.documentElement.style.fontSize = `${FONT_PX[s.fontSize]}px`;
}

/** Wipe everything we own back to defaults. */
export function resetAll(): void {
  if (settleTimer !== null) {
    clearTimeout(settleTimer);
    settleTimer = null;
  }
  const hadToken = baseline !== "";
  baseline = "";
  setSettings(DEFAULT);
  save(DEFAULT);
  applyToDocument(DEFAULT);
  // Epoch last, so reactions to it see the cleared token.
  if (hadToken) setEpoch(epoch() + 1);
}

// ---------------------------------------------------------------------------
// Drawer open/close
// ---------------------------------------------------------------------------

const [open, setOpen] = createSignal(false);
export const useSettingsOpen = () => open;
export const setSettingsOpen = (v: boolean) => setOpen(v);
export const toggleSettings = () => setOpen(!open());
