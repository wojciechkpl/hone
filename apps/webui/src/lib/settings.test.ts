import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const KEY = "hone-webui:settings";

async function loadModule() {
  vi.resetModules();
  return await import("./settings");
}

beforeEach(() => {
  localStorage.clear();
});

describe("settings token (A1)", () => {
  it("test_load_when_nothing_stored_should_default_token_to_empty_string", async () => {
    const s = await loadModule();
    expect(s.useSettings()().token).toBe("");
  });

  it("test_load_when_token_stored_should_return_it", async () => {
    localStorage.setItem(KEY, JSON.stringify({ fontSize: "large", token: "abc" }));
    const s = await loadModule();
    expect(s.useSettings()().token).toBe("abc");
    expect(s.useSettings()().fontSize).toBe("large");
  });

  it.each([[42], [null], [{}], [["x"]], [true]])(
    "test_load_when_stored_token_is_not_a_string_should_use_empty_string (%j)",
    async (bad) => {
      localStorage.setItem(KEY, JSON.stringify({ token: bad }));
      const s = await loadModule();
      expect(s.useSettings()().token).toBe("");
    },
  );

  it("test_load_when_legacy_daemon_url_override_stored_should_drop_it", async () => {
    localStorage.setItem(
      KEY,
      JSON.stringify({ fontSize: "small", daemonUrlOverride: "http://x:1", token: "t" }),
    );
    const s = await loadModule();
    const cur = s.useSettings()() as unknown as Record<string, unknown>;
    expect("daemonUrlOverride" in cur).toBe(false);
    expect(Object.keys(cur).sort()).toEqual(["fontSize", "token"]);
  });

  it("test_load_when_json_is_corrupt_should_fall_back_to_defaults", async () => {
    localStorage.setItem(KEY, "{not json");
    const s = await loadModule();
    expect(s.useSettings()().token).toBe("");
    expect(s.useSettings()().fontSize).toBe("medium");
  });

  it("test_update_when_token_given_should_persist_to_local_storage", async () => {
    const s = await loadModule();
    s.update({ token: "secret" });
    expect(s.useSettings()().token).toBe("secret");
    const stored = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    expect(stored.token).toBe("secret");
    expect("daemonUrlOverride" in stored).toBe(false);
  });

  it("test_update_when_token_given_should_survive_a_reload", async () => {
    const s = await loadModule();
    s.update({ token: "persisted" });
    const again = await loadModule();
    expect(again.useSettings()().token).toBe("persisted");
  });
});

describe("tokenEpoch (R2 + R3: waits for typing to stop)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  /** Let the settle wait run out. */
  function settle(s: { TOKEN_SETTLE_MS: number }) {
    vi.advanceTimersByTime(s.TOKEN_SETTLE_MS);
  }

  it("test_token_settle_ms_should_be_400", async () => {
    const s = await loadModule();
    expect(s.TOKEN_SETTLE_MS).toBe(400);
  });

  it("test_token_epoch_when_module_loaded_should_start_at_zero", async () => {
    const s = await loadModule();
    expect(s.tokenEpoch()).toBe(0);
  });

  it("test_token_epoch_when_stored_token_loaded_should_still_start_at_zero", async () => {
    localStorage.setItem(KEY, JSON.stringify({ token: "abc" }));
    const s = await loadModule();
    vi.advanceTimersByTime(5000);
    expect(s.tokenEpoch()).toBe(0);
  });

  it("test_update_when_token_given_should_save_it_at_once", async () => {
    const s = await loadModule();
    s.update({ token: "abc" });
    expect(s.useSettings()().token).toBe("abc");
    expect(JSON.parse(localStorage.getItem(KEY) ?? "{}").token).toBe("abc");
    const api = await import("./api");
    expect(api.authHeaders()).toEqual({ authorization: "Bearer abc" });
  });

  it("test_token_epoch_when_less_than_settle_ms_passed_should_not_change", async () => {
    const s = await loadModule();
    s.update({ token: "a" });
    vi.advanceTimersByTime(s.TOKEN_SETTLE_MS - 1);
    expect(s.tokenEpoch()).toBe(0);
  });

  it("test_token_epoch_when_settle_ms_passed_should_rise_exactly_once", async () => {
    const s = await loadModule();
    s.update({ token: "a" });
    settle(s);
    expect(s.tokenEpoch()).toBe(1);
    vi.advanceTimersByTime(10_000);
    expect(s.tokenEpoch()).toBe(1);
  });

  it("test_token_epoch_when_each_update_restarts_the_wait_should_rise_once_after_the_last", async () => {
    const s = await loadModule();
    s.update({ token: "a" });
    vi.advanceTimersByTime(300);
    s.update({ token: "ab" });
    vi.advanceTimersByTime(300);
    expect(s.tokenEpoch()).toBe(0);
    s.update({ token: "abc" });
    vi.advanceTimersByTime(399);
    expect(s.tokenEpoch()).toBe(0);
    vi.advanceTimersByTime(1);
    expect(s.tokenEpoch()).toBe(1);
  });

  it("test_token_epoch_when_token_changes_twice_with_waits_should_go_up_by_one_each", async () => {
    const s = await loadModule();
    s.update({ token: "a" });
    settle(s);
    s.update({ token: "b" });
    settle(s);
    expect(s.tokenEpoch()).toBe(2);
  });

  it("test_token_epoch_when_typed_then_deleted_back_within_wait_should_not_rise", async () => {
    const s = await loadModule();
    s.update({ token: "abc" });
    s.update({ token: "" });
    settle(s);
    expect(s.tokenEpoch()).toBe(0);
  });

  it("test_token_epoch_when_edited_back_to_stored_token_within_wait_should_not_rise", async () => {
    localStorage.setItem(KEY, JSON.stringify({ token: "base" }));
    const s = await loadModule();
    s.update({ token: "base2" });
    s.update({ token: " base " });
    settle(s);
    expect(s.tokenEpoch()).toBe(0);
  });

  it("test_token_epoch_when_same_token_set_again_should_not_change", async () => {
    const s = await loadModule();
    s.update({ token: "a" });
    settle(s);
    s.update({ token: "a" });
    settle(s);
    expect(s.tokenEpoch()).toBe(1);
  });

  it("test_token_epoch_when_same_token_with_extra_spaces_should_not_change", async () => {
    const s = await loadModule();
    s.update({ token: "a" });
    settle(s);
    s.update({ token: "  a \n" });
    settle(s);
    expect(s.tokenEpoch()).toBe(1);
  });

  it("test_token_epoch_when_first_token_is_only_whitespace_should_not_change", async () => {
    const s = await loadModule();
    s.update({ token: "   " });
    settle(s);
    expect(s.tokenEpoch()).toBe(0);
  });

  it("test_token_epoch_when_patch_has_no_token_should_not_start_a_wait_or_change", async () => {
    const s = await loadModule();
    s.update({ token: "a" });
    settle(s);
    s.update({ fontSize: "large" });
    settle(s);
    expect(s.tokenEpoch()).toBe(1);
  });

  it("test_token_epoch_when_font_size_update_comes_mid_wait_should_not_restart_it", async () => {
    const s = await loadModule();
    s.update({ token: "a" });
    vi.advanceTimersByTime(300);
    s.update({ fontSize: "large" });
    vi.advanceTimersByTime(100);
    expect(s.tokenEpoch()).toBe(1);
  });

  it("test_token_epoch_when_reset_all_with_token_raised_should_rise_at_once", async () => {
    const s = await loadModule();
    s.update({ token: "a" });
    settle(s);
    s.resetAll();
    expect(s.tokenEpoch()).toBe(2);
    expect(s.useSettings()().token).toBe("");
  });

  it("test_token_epoch_when_reset_all_with_stored_token_should_rise_at_once", async () => {
    localStorage.setItem(KEY, JSON.stringify({ token: "stored" }));
    const s = await loadModule();
    s.resetAll();
    expect(s.tokenEpoch()).toBe(1);
  });

  it("test_token_epoch_when_reset_all_with_empty_token_should_not_change", async () => {
    const s = await loadModule();
    s.resetAll();
    settle(s);
    expect(s.tokenEpoch()).toBe(0);
  });

  it("test_reset_all_when_wait_pending_and_token_at_last_raise_empty_should_cancel_without_raise", async () => {
    const s = await loadModule();
    s.update({ token: "typing" });
    s.resetAll();
    expect(s.tokenEpoch()).toBe(0);
    vi.advanceTimersByTime(10_000);
    expect(s.tokenEpoch()).toBe(0);
  });

  it("test_reset_all_when_wait_pending_and_token_at_last_raise_nonempty_should_raise_once_and_cancel", async () => {
    const s = await loadModule();
    s.update({ token: "first" });
    settle(s);
    expect(s.tokenEpoch()).toBe(1);
    s.update({ token: "second" });
    s.resetAll();
    expect(s.tokenEpoch()).toBe(2);
    vi.advanceTimersByTime(10_000);
    expect(s.tokenEpoch()).toBe(2);
  });
});
