// The single door to the daemon.
//
// The web UI is always served by the `honed` it talks to, so every request
// goes to a relative path on the same origin (in dev, vite proxies it).
// `apiFetch` is the only function in `src/` allowed to call `fetch`, so no
// request can skip the token.

import { createSignal, type Accessor } from "solid-js";
import { tokenEpoch, useSettings } from "./settings";

export const UNAUTHORIZED_MESSAGE =
  "This daemon needs a token. Open Settings and paste it.";

/** Paths that answer without a token; they never change the 401 flag. */
export const PUBLIC_PATHS: ReadonlySet<string> = new Set(["/health"]);

export type ApiInit = Omit<RequestInit, "headers"> & {
  headers?: Record<string, string>;
};

// The flag remembers the token epoch it was raised in, so changing the
// token hides the banner until a request with the new token gets a 401.
const [flag, setFlag] = createSignal<{ epoch: number } | null>(null);
/** True only when a 401 was seen during the current token epoch. */
export const unauthorized: Accessor<boolean> = () => {
  const f = flag();
  return f !== null && f.epoch === tokenEpoch();
};

const VISIBLE_ASCII = /^[\x21-\x7e]+$/;

export function authHeaders(): Record<string, string> {
  const token = useSettings()()
    .token.trim()
    .replace(/^bearer\s+/i, "")
    .trim();
  return token !== "" && VISIBLE_ASCII.test(token)
    ? { authorization: `Bearer ${token}` }
    : {};
}

export async function apiFetch(path: string, init: ApiInit = {}): Promise<Response> {
  if (
    !path.startsWith("/") ||
    path.startsWith("//") ||
    new URL(path, location.origin).origin !== location.origin
  ) {
    throw new Error(`apiFetch: path must be same-origin and start with a single "/": ${path}`);
  }
  const headers: Record<string, string> = {};
  for (const [k, v] of Object.entries(init.headers ?? {})) {
    if (k.toLowerCase() !== "authorization") headers[k] = v;
  }
  Object.assign(headers, authHeaders());
  const sentEpoch = tokenEpoch();
  const resp = await fetch(path, { ...init, headers });
  const isPublic = PUBLIC_PATHS.has(path.split("?")[0] ?? path);
  if (!isPublic && tokenEpoch() === sentEpoch) {
    if (resp.status === 401) setFlag({ epoch: sentEpoch });
    else if (resp.ok) setFlag(null);
  }
  return resp;
}

function failure(path: string, resp: Response): Error {
  return new Error(resp.status === 401 ? UNAUTHORIZED_MESSAGE : `${path} → ${resp.status}`);
}

export async function getJson<T>(path: string): Promise<T> {
  const resp = await apiFetch(path);
  if (!resp.ok) throw failure(path, resp);
  return (await resp.json()) as T;
}

export async function postJson(path: string, body: unknown): Promise<Response> {
  return apiFetch(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

export type DaemonHealth = { status: string };

/** Wire shape of GET /agents — see crates/hone-server/src/discovery.rs */
export type AgentSummary = {
  name: string;
  description: string;
  model: string;
  tools: string[];
  sub_agents: string[];
  has_sandbox_profile: boolean;
  source: "builtin" | "user" | "project";
};

/** Wire shape of GET /files — see crates/hone-server/src/files_routes.rs */
export type FileEntry = {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
};

export async function fetchText(path: string): Promise<string> {
  const resp = await apiFetch(path);
  if (!resp.ok) throw failure(path, resp);
  return resp.text();
}

export async function deleteRequest(path: string): Promise<Response> {
  return apiFetch(path, { method: "DELETE" });
}

// ---- Tunnel (POST/DELETE/GET /tunnel) ----

export type TunnelInfo = {
  url: string;
  local_port: number;
  is_active: boolean;
};

// ---- Team usage / governance ----
// Wire shape mirrors hone-server::governance::TeamUsage.

export type ModelUsage = {
  tokens: number;
  cost_usd: number;
};

export type TeamUsage = {
  total_tokens: number;
  total_cost_usd: number;
  /** keyed by model id */
  by_model: Record<string, ModelUsage>;
};

// ---- Recipes (workflows) ----

/** Wire shape of GET /recipes — see crates/hone-server/src/discovery.rs */
export type RecipeSummary = {
  name: string;
  description: string | null;
  step_count: number;
  has_test_cmd: boolean;
  source: "builtin" | "user" | "project";
  path: string;
};

export type RecipeStep = {
  name: string;
  prompt: string;
};

/** Wire shape of GET /recipes/{name} */
export type RecipeDetail = {
  name: string;
  description: string | null;
  steps: RecipeStep[];
  test_cmd: string | null;
  source: "builtin" | "user" | "project";
  path: string;
};

/** Body shape for POST /recipes */
export type CreateRecipeRequest = {
  name: string;
  description?: string | null;
  steps: RecipeStep[];
  test_cmd?: string | null;
};

// ---- Collaborative sessions ----

export type ParticipantRole = "Owner" | "Editor" | "Viewer";
export type Participant = {
  user_id: string;
  name: string;
  role: ParticipantRole;
  joined_at: number;
};
