import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const KEY = "hone-webui:settings";

type Api = typeof import("./api");

async function loadApi(token?: string): Promise<Api> {
  vi.resetModules();
  localStorage.clear();
  if (token !== undefined) localStorage.setItem(KEY, JSON.stringify({ token }));
  return await import("./api");
}

function stubFetch(status = 200, body: unknown = {}) {
  const fn = vi.fn(async (_input: unknown, _init?: RequestInit) => {
    // Null-body statuses cannot carry a body (Fetch spec; undici throws).
    if ([101, 103, 204, 205, 304].includes(status)) return new Response(null, { status });
    return new Response(typeof body === "string" ? body : JSON.stringify(body), { status });
  });
  vi.stubGlobal("fetch", fn);
  return fn;
}

function headersOf(init: RequestInit | undefined): Record<string, string> {
  return (init?.headers ?? {}) as Record<string, string>;
}

beforeEach(() => {
  localStorage.clear();
  vi.useFakeTimers();
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** Let the token-settle wait (R3) run out so the epoch rises. */
function settle(settings: { TOKEN_SETTLE_MS: number }) {
  vi.advanceTimersByTime(settings.TOKEN_SETTLE_MS);
}

describe("authHeaders", () => {
  it("test_auth_headers_when_token_empty_should_return_empty_object", async () => {
    const api = await loadApi("");
    expect(api.authHeaders()).toEqual({});
  });

  it("test_auth_headers_when_token_only_whitespace_should_return_empty_object", async () => {
    const api = await loadApi("   \n");
    expect(api.authHeaders()).toEqual({});
  });

  it("test_auth_headers_when_token_set_should_return_bearer", async () => {
    const api = await loadApi("abc");
    expect(api.authHeaders()).toEqual({ authorization: "Bearer abc" });
  });

  it("test_auth_headers_when_token_has_surrounding_whitespace_should_send_trimmed", async () => {
    const api = await loadApi("  abc \n");
    expect(api.authHeaders()).toEqual({ authorization: "Bearer abc" });
  });

  it("test_auth_headers_when_token_updated_at_runtime_should_use_new_value", async () => {
    const api = await loadApi("");
    const settings = await import("./settings");
    settings.update({ token: "later" });
    expect(api.authHeaders()).toEqual({ authorization: "Bearer later" });
  });
});

describe("apiFetch", () => {
  it("test_api_fetch_when_called_should_request_path_exactly_as_given", async () => {
    const api = await loadApi("");
    const f = stubFetch();
    await api.apiFetch("/agents?x=1");
    expect(f.mock.calls[0]?.[0]).toBe("/agents?x=1");
  });

  it("test_api_fetch_when_token_set_should_add_authorization_header", async () => {
    const api = await loadApi("abc");
    const f = stubFetch();
    await api.apiFetch("/agents");
    expect(headersOf(f.mock.calls[0]?.[1]).authorization).toBe("Bearer abc");
  });

  it("test_api_fetch_when_no_token_should_not_send_authorization", async () => {
    const api = await loadApi("");
    const f = stubFetch();
    await api.apiFetch("/agents");
    expect("authorization" in headersOf(f.mock.calls[0]?.[1])).toBe(false);
  });

  it("test_api_fetch_when_caller_has_headers_should_keep_them_and_merge_auth", async () => {
    const api = await loadApi("abc");
    const f = stubFetch();
    await api.apiFetch("/x", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: "{}",
    });
    const init = f.mock.calls[0]?.[1];
    expect(init?.method).toBe("POST");
    expect(init?.body).toBe("{}");
    expect(headersOf(init)).toMatchObject({
      "content-type": "application/json",
      authorization: "Bearer abc",
    });
  });

  it("test_api_fetch_when_401_should_set_unauthorized_true", async () => {
    const api = await loadApi("");
    stubFetch(401);
    expect(api.unauthorized()).toBe(false);
    await api.apiFetch("/agents");
    expect(api.unauthorized()).toBe(true);
  });

  it("test_api_fetch_when_2xx_after_401_should_clear_unauthorized", async () => {
    const api = await loadApi("");
    stubFetch(401);
    await api.apiFetch("/a");
    stubFetch(204);
    await api.apiFetch("/a");
    expect(api.unauthorized()).toBe(false);
  });

  it.each([404, 500, 503])(
    "test_api_fetch_when_status_%i_should_leave_unauthorized_alone",
    async (status) => {
      const api = await loadApi("");
      stubFetch(401);
      await api.apiFetch("/a");
      stubFetch(status);
      await api.apiFetch("/a");
      expect(api.unauthorized()).toBe(true);

      const api2 = await loadApi("");
      stubFetch(status);
      await api2.apiFetch("/a");
      expect(api2.unauthorized()).toBe(false);
    },
  );

  it("test_api_fetch_when_network_error_should_reject_and_leave_signal", async () => {
    const api = await loadApi("");
    vi.stubGlobal("fetch", vi.fn(async () => {
      throw new TypeError("network down");
    }));
    await expect(api.apiFetch("/a")).rejects.toThrow("network down");
    expect(api.unauthorized()).toBe(false);
  });

  it("test_unauthorized_when_module_loaded_should_start_false", async () => {
    const api = await loadApi("");
    expect(api.unauthorized()).toBe(false);
  });
});

describe("UNAUTHORIZED_MESSAGE", () => {
  it("test_unauthorized_message_should_match_spec_text", async () => {
    const api = await loadApi("");
    expect(api.UNAUTHORIZED_MESSAGE).toBe(
      "This daemon needs a token. Open Settings and paste it.",
    );
  });
});

describe("getJson", () => {
  it("test_get_json_when_ok_should_parse_body_and_send_token", async () => {
    const api = await loadApi("abc");
    const f = stubFetch(200, { a: 1 });
    await expect(api.getJson<{ a: number }>("/agents")).resolves.toEqual({ a: 1 });
    expect(f.mock.calls[0]?.[0]).toBe("/agents");
    expect(headersOf(f.mock.calls[0]?.[1]).authorization).toBe("Bearer abc");
  });

  it("test_get_json_when_401_should_throw_unauthorized_message_and_set_signal", async () => {
    const api = await loadApi("");
    stubFetch(401);
    expect(api.UNAUTHORIZED_MESSAGE).toBeTruthy();
    await expect(api.getJson("/agents")).rejects.toThrow(api.UNAUTHORIZED_MESSAGE);
    expect(api.unauthorized()).toBe(true);
  });

  it("test_get_json_when_500_should_throw_path_arrow_status", async () => {
    const api = await loadApi("");
    stubFetch(500);
    expect(api.apiFetch).toBeTypeOf("function");
    await expect(api.getJson("/agents")).rejects.toThrow("/agents → 500");
  });
});

describe("postJson", () => {
  it("test_post_json_when_called_should_post_json_body_with_auth", async () => {
    const api = await loadApi("abc");
    const f = stubFetch(200, {});
    const resp = await api.postJson("/recipes", { name: "n" });
    expect(resp.status).toBe(200);
    const [url, init] = f.mock.calls[0]!;
    expect(url).toBe("/recipes");
    expect(init?.method).toBe("POST");
    expect(init?.body).toBe(JSON.stringify({ name: "n" }));
    expect(headersOf(init)).toMatchObject({
      "content-type": "application/json",
      authorization: "Bearer abc",
    });
  });

  it("test_post_json_when_401_should_return_response_and_set_signal", async () => {
    const api = await loadApi("");
    stubFetch(401);
    const resp = await api.postJson("/x", {});
    expect(resp.status).toBe(401);
    expect(api.unauthorized()).toBe(true);
  });
});

describe("fetchText", () => {
  it("test_fetch_text_when_ok_should_return_text_with_auth", async () => {
    const api = await loadApi("abc");
    const f = stubFetch(200, "hello");
    await expect(api.fetchText("/files/a")).resolves.toBe("hello");
    expect(headersOf(f.mock.calls[0]?.[1]).authorization).toBe("Bearer abc");
  });

  it("test_fetch_text_when_401_should_throw_unauthorized_message", async () => {
    const api = await loadApi("");
    stubFetch(401);
    expect(api.UNAUTHORIZED_MESSAGE).toBeTruthy();
    await expect(api.fetchText("/files/a")).rejects.toThrow(api.UNAUTHORIZED_MESSAGE);
  });

  it("test_fetch_text_when_404_should_throw_path_arrow_status", async () => {
    const api = await loadApi("");
    stubFetch(404);
    expect(api.apiFetch).toBeTypeOf("function");
    await expect(api.fetchText("/files/a")).rejects.toThrow("/files/a → 404");
  });
});

describe("deleteRequest", () => {
  it("test_delete_request_when_called_should_send_delete_with_auth", async () => {
    const api = await loadApi("abc");
    const f = stubFetch(200);
    await api.deleteRequest("/sessions/1");
    const [url, init] = f.mock.calls[0]!;
    expect(url).toBe("/sessions/1");
    expect(init?.method).toBe("DELETE");
    expect(headersOf(init).authorization).toBe("Bearer abc");
  });
});

describe("removed exports", () => {
  it("test_base_url_export_should_be_removed", async () => {
    const api = (await loadApi("")) as Record<string, unknown>;
    expect("baseUrl" in api).toBe(false);
  });
});

// ---------------------------------------------------------------------------
// Round 2 (R2)
// ---------------------------------------------------------------------------

async function loadBoth(token = "") {
  const api = await loadApi(token);
  const settings = await import("./settings");
  return { api, settings };
}

/** A fetch whose response the test releases by hand. */
function deferredFetch(status: number) {
  let release: () => void = () => {};
  const gate = new Promise<void>((r) => {
    release = r;
  });
  const fn = vi.fn(async (_u: unknown, _i?: RequestInit) => {
    await gate;
    return new Response(status === 204 ? null : "{}", { status });
  });
  vi.stubGlobal("fetch", fn);
  return { fn, release };
}

describe("public paths (R2)", () => {
  it("test_public_paths_should_contain_health", async () => {
    const api = await loadApi("");
    expect(api.PUBLIC_PATHS.has("/health")).toBe(true);
  });

  it("test_api_fetch_when_health_200_after_401_should_leave_unauthorized_true", async () => {
    const api = await loadApi("");
    stubFetch(401);
    await api.apiFetch("/agents");
    expect(api.unauthorized()).toBe(true);
    stubFetch(200);
    await api.apiFetch("/health");
    expect(api.unauthorized()).toBe(true);
  });

  it("test_api_fetch_when_health_with_query_200_after_401_should_leave_unauthorized_true", async () => {
    const api = await loadApi("");
    stubFetch(401);
    await api.apiFetch("/agents");
    stubFetch(200);
    await api.apiFetch("/health?x=1");
    expect(api.unauthorized()).toBe(true);
  });

  it("test_api_fetch_when_health_401_should_not_set_unauthorized", async () => {
    const api = await loadApi("");
    stubFetch(401);
    await api.apiFetch("/health");
    expect(api.unauthorized()).toBe(false);
  });
});

describe("token epochs (R2)", () => {
  it("test_api_fetch_when_401_arrives_after_token_change_should_leave_flag_false", async () => {
    const { api, settings } = await loadBoth("old");
    const { release } = deferredFetch(401);
    const pending = api.apiFetch("/agents");
    settings.update({ token: "new" });
    settle(settings);
    release();
    await pending;
    expect(api.unauthorized()).toBe(false);
  });

  it("test_api_fetch_when_2xx_arrives_after_token_change_should_not_clear_new_flag", async () => {
    const { api, settings } = await loadBoth("old");
    const slow = deferredFetch(200);
    const pending = api.apiFetch("/agents");
    settings.update({ token: "new" });
    settle(settings);
    stubFetch(401);
    await api.apiFetch("/agents");
    expect(api.unauthorized()).toBe(true);
    vi.stubGlobal("fetch", slow.fn);
    slow.release();
    await pending;
    expect(api.unauthorized()).toBe(true);
  });

  it("test_unauthorized_when_token_changes_after_401_should_be_false_at_once", async () => {
    const { api, settings } = await loadBoth("old");
    stubFetch(401);
    await api.apiFetch("/agents");
    expect(api.unauthorized()).toBe(true);
    settings.update({ token: "new" });
    settle(settings);
    expect(api.unauthorized()).toBe(false);
  });

  it("test_unauthorized_when_same_token_resaved_after_401_should_stay_true", async () => {
    const { api, settings } = await loadBoth("same");
    stubFetch(401);
    await api.apiFetch("/agents");
    settings.update({ token: " same " });
    settle(settings);
    expect(api.unauthorized()).toBe(true);
  });

  it("test_unauthorized_when_401_under_new_token_should_be_true_again", async () => {
    const { api, settings } = await loadBoth("old");
    stubFetch(401);
    await api.apiFetch("/agents");
    settings.update({ token: "new" });
    settle(settings);
    await api.apiFetch("/agents");
    expect(api.unauthorized()).toBe(true);
  });
});

describe("path validation (R2)", () => {
  it.each(["//evil.example/x", "http://x/y", "relative", "", "/\\evil.example/x", "/\t/evil.example/x", "/\n/evil.example/x"])(
    "test_api_fetch_when_path_is_%j_should_reject_and_never_call_fetch",
    async (path) => {
      const api = await loadApi("abc");
      const f = stubFetch();
      await expect(api.apiFetch(path)).rejects.toBeInstanceOf(Error);
      expect(f).not.toHaveBeenCalled();
    },
  );

  it.each(["/agents?x=1", "/sessions/a%2Fb", "/health", "/a/b/c?x=/y"])(
    "test_api_fetch_when_path_is_normal_%s_should_still_go_through_unchanged",
    async (path) => {
      const api = await loadApi("");
      const f = stubFetch();
      await api.apiFetch(path);
      expect(f).toHaveBeenCalledTimes(1);
      expect(f.mock.calls[0]?.[0]).toBe(path);
    },
  );

  it("test_api_fetch_when_path_is_single_slash_rooted_should_call_fetch", async () => {
    const api = await loadApi("");
    const f = stubFetch();
    await api.apiFetch("/ok");
    expect(f).toHaveBeenCalledTimes(1);
  });
});

describe("header hygiene (R2)", () => {
  it("test_api_fetch_when_caller_sends_capital_authorization_should_replace_it_with_one", async () => {
    const api = await loadApi("stored");
    const f = stubFetch();
    await api.apiFetch("/x", { headers: { Authorization: "Bearer attacker", "x-keep": "1" } });
    const h = headersOf(f.mock.calls[0]?.[1]);
    const auth = Object.entries(h).filter(([k]) => k.toLowerCase() === "authorization");
    expect(auth).toHaveLength(1);
    expect(auth[0]![1]).toBe("Bearer stored");
    expect(h["x-keep"]).toBe("1");
  });

  it("test_api_fetch_when_caller_sends_authorization_and_no_token_should_send_none", async () => {
    const api = await loadApi("");
    const f = stubFetch();
    await api.apiFetch("/x", { headers: { AUTHORIZATION: "Bearer attacker" } });
    const h = headersOf(f.mock.calls[0]?.[1]);
    expect(Object.keys(h).filter((k) => k.toLowerCase() === "authorization")).toEqual([]);
  });

  it.each(["tök", "a b", "tab\there", "emoji\u{1F600}", "nul\u0000x"])(
    "test_auth_headers_when_token_is_%j_should_send_nothing",
    async (token) => {
      const api = await loadApi(token);
      expect(api.authHeaders()).toEqual({});
      const f = stubFetch();
      await api.apiFetch("/x");
      const h = headersOf(f.mock.calls[0]?.[1]);
      expect(Object.keys(h).filter((k) => k.toLowerCase() === "authorization")).toEqual([]);
    },
  );

  it("test_auth_headers_when_token_is_visible_ascii_should_send_it", async () => {
    const api = await loadApi("aZ09!~-._");
    expect(api.authHeaders()).toEqual({ authorization: "Bearer aZ09!~-._" });
  });
});

describe("remaining 401 paths and token secrecy (R2)", () => {
  it("test_delete_request_when_401_should_set_unauthorized", async () => {
    const api = await loadApi("");
    stubFetch(401);
    await api.deleteRequest("/sessions/1");
    expect(api.unauthorized()).toBe(true);
  });

  it("test_api_requests_with_token_should_never_log_it_to_the_console", async () => {
    const secret = "sup3r-s3cret-token";
    const spies = (["log", "info", "warn", "error", "debug", "trace"] as const).map((m) =>
      vi.spyOn(console, m).mockImplementation(() => {}),
    );
    try {
      const api = await loadApi(secret);
      stubFetch(401);
      await api.apiFetch("/agents");
      await api.getJson("/agents").catch(() => {});
      await api.postJson("/x", { a: 1 });
      await api.fetchText("/x").catch(() => {});
      await api.deleteRequest("/x");
      stubFetch(500);
      await api.getJson("/agents").catch(() => {});
      for (const spy of spies) {
        expect(JSON.stringify(spy.mock.calls)).not.toContain(secret);
      }
    } finally {
      for (const spy of spies) spy.mockRestore();
    }
  });
});

describe("ApiInit type (R2)", () => {
  it("test_api_init_when_headers_is_a_headers_object_should_not_type_check", async () => {
    const api = await loadApi("");
    stubFetch();
    // The directive below fails `tsc` while apiFetch still accepts RequestInit.
    // @ts-expect-error R2: ApiInit.headers is Record<string, string> only
    const p = api.apiFetch("/x", { headers: new Headers({ a: "b" }) });
    await p.catch(() => {});
  });
});

describe("reload on token change (regression)", () => {
  it("test_token_change_when_a_reactive_reload_fires_should_send_the_new_token_and_clear_banner", async () => {
    const { api, settings } = await loadBoth("");
    // Import solid-js after resetModules so it is the instance api.ts uses.
    const solid = await import("solid-js");
    stubFetch(401);
    await api.apiFetch("/agents");
    expect(api.unauthorized()).toBe(true);

    const f = stubFetch(200);
    const pending: Promise<Response>[] = [];
    const dispose = solid.createRoot((d) => {
      // What a component does: reload whenever the token epoch changes.
      solid.createComputed(
        solid.on(
          settings.tokenEpoch,
          () => {
            pending.push(api.apiFetch("/agents"));
          },
          { defer: true },
        ),
      );
      return d;
    });
    try {
      settings.update({ token: "new" });
      settle(settings);
      await Promise.all(pending);
      expect(f).toHaveBeenCalledTimes(1);
      expect(headersOf(f.mock.calls[0]?.[1]).authorization).toBe("Bearer new");
      expect(api.unauthorized()).toBe(false);
    } finally {
      dispose();
    }
  });

  it("test_token_change_when_a_resource_reloads_should_send_the_new_token", async () => {
    const { api, settings } = await loadBoth("");
    const solid = await import("solid-js");
    const f = stubFetch(200);
    const dispose = solid.createRoot((d) => {
      const [res] = solid.createResource(settings.tokenEpoch, () => api.apiFetch("/agents"));
      void res;
      return d;
    });
    try {
      await Promise.resolve();
      f.mockClear();
      settings.update({ token: "new" });
      settle(settings);
      await vi.waitFor(() => expect(f).toHaveBeenCalledTimes(1));
      expect(headersOf(f.mock.calls[0]?.[1]).authorization).toBe("Bearer new");
    } finally {
      dispose();
    }
  });
});

describe("leading Bearer in a pasted token (R3)", () => {
  it.each([
    ["Bearer abc", "abc"],
    ["bearer   abc", "abc"],
    ["BEARER\tabc", "abc"],
    ["  Bearer abc  ", "abc"],
    ["BeArEr abc.def-1", "abc.def-1"],
  ])("test_auth_headers_when_stored_token_is_%j_should_send_one_bearer_prefix", async (stored, sent) => {
    const api = await loadApi(stored);
    expect(api.authHeaders()).toEqual({ authorization: `Bearer ${sent}` });
    const f = stubFetch();
    await api.apiFetch("/x");
    expect(headersOf(f.mock.calls[0]?.[1]).authorization).toBe(`Bearer ${sent}`);
  });

  it("test_auth_headers_when_token_is_bearerabc_without_whitespace_should_not_strip", async () => {
    const api = await loadApi("Bearerabc");
    expect(api.authHeaders()).toEqual({ authorization: "Bearer Bearerabc" });
  });

  it("test_auth_headers_when_token_is_only_the_word_bearer_should_not_strip", async () => {
    const api = await loadApi("Bearer");
    expect(api.authHeaders()).toEqual({ authorization: "Bearer Bearer" });
  });

  it("test_auth_headers_when_bearer_prefix_present_should_not_rewrite_the_stored_value", async () => {
    const api = await loadApi("Bearer abc");
    api.authHeaders();
    const stored = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    expect(stored.token).toBe("Bearer abc");
    const settings = await import("./settings");
    expect(settings.useSettings()().token).toBe("Bearer abc");
  });
});

describe("typing a token does not storm the daemon (R3)", () => {
  it("test_resource_when_64_keystrokes_30ms_apart_should_reload_once_with_the_full_token", async () => {
    const { api, settings } = await loadBoth("");
    const solid = await import("solid-js");
    const f = stubFetch(200);
    const full = "t".repeat(64);
    const dispose = solid.createRoot((d) => {
      const [res] = solid.createResource(settings.tokenEpoch, () => api.apiFetch("/agents"));
      void res;
      return d;
    });
    try {
      await Promise.resolve();
      expect(f).toHaveBeenCalledTimes(1); // the initial load
      f.mockClear();
      for (let i = 1; i <= 64; i++) {
        settings.update({ token: full.slice(0, i) });
        vi.advanceTimersByTime(30);
      }
      expect(f).not.toHaveBeenCalled(); // still typing
      vi.advanceTimersByTime(settings.TOKEN_SETTLE_MS);
      await Promise.resolve();
      expect(f).toHaveBeenCalledTimes(1);
      expect(headersOf(f.mock.calls[0]?.[1]).authorization).toBe(`Bearer ${full}`);
    } finally {
      dispose();
    }
  });

  it("test_requests_while_typing_should_carry_the_latest_saved_token", async () => {
    const { api, settings } = await loadBoth("");
    const f = stubFetch(200);
    settings.update({ token: "abc" });
    await api.apiFetch("/x");
    expect(headersOf(f.mock.calls[0]?.[1]).authorization).toBe("Bearer abc");
  });
});

