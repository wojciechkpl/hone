import { afterEach, describe, expect, it, vi } from "vitest";

const KEY = "hone-webui:settings";

async function loadSse(token = "") {
  vi.resetModules();
  localStorage.clear();
  localStorage.setItem(KEY, JSON.stringify({ token }));
  const sse = await import("./sse");
  const api = await import("./api");
  return { sse, api };
}

function sseResponse(frames: string[]): Response {
  const enc = new TextEncoder();
  const stream = new ReadableStream<Uint8Array>({
    start(c) {
      for (const f of frames) c.enqueue(enc.encode(f));
      c.close();
    },
  });
  return new Response(stream, { status: 200 });
}

function stubFetch(resp: () => Response) {
  const fn = vi.fn(async (_u: unknown, _i?: RequestInit) => resp());
  vi.stubGlobal("fetch", fn);
  return fn;
}

function closed(handlers: { onClose?: () => void }): Promise<void> {
  return new Promise((res) => {
    handlers.onClose = res;
  });
}

afterEach(() => vi.unstubAllGlobals());

describe("streamRun", () => {
  it("test_stream_run_when_called_should_post_run_with_headers_and_token", async () => {
    const { sse } = await loadSse("abc");
    const f = stubFetch(() => sseResponse([]));
    const h: { onEvent: () => void; onClose?: () => void } = { onEvent: () => {} };
    const done = closed(h);
    sse.streamRun({ prompt: "hi" }, h);
    await done;
    const [url, init] = f.mock.calls[0]!;
    expect(url).toBe("/run");
    expect(init?.method).toBe("POST");
    expect(init?.body).toBe(JSON.stringify({ prompt: "hi" }));
    expect(init?.headers).toMatchObject({
      "content-type": "application/json",
      accept: "text/event-stream",
      authorization: "Bearer abc",
    });
  });

  it("test_stream_run_when_no_token_should_omit_authorization", async () => {
    const { sse } = await loadSse("");
    const f = stubFetch(() => sseResponse([]));
    const h: { onEvent: () => void; onClose?: () => void } = { onEvent: () => {} };
    const done = closed(h);
    sse.streamRun({ prompt: "hi" }, h);
    await done;
    expect("authorization" in ((f.mock.calls[0]![1]?.headers as object) ?? {})).toBe(false);
  });

  it("test_stream_run_when_events_arrive_should_deliver_them_then_close", async () => {
    const { sse } = await loadSse("");
    stubFetch(() => sseResponse(['data: {"type":"a"}\n\n', 'data: {"type":"b"}\n\n']));
    const events: unknown[] = [];
    const h: { onEvent: (e: unknown) => void; onClose?: () => void } = {
      onEvent: (e) => events.push(e),
    };
    const done = closed(h);
    sse.streamRun({ prompt: "hi" }, h);
    await done;
    expect(events).toEqual([{ type: "a" }, { type: "b" }]);
  });

  it("test_stream_run_when_401_should_report_unauthorized_message_then_close", async () => {
    const { sse, api } = await loadSse("");
    stubFetch(() => new Response("nope", { status: 401 }));
    const order: string[] = [];
    const errors: string[] = [];
    const h = {
      onEvent: () => {},
      onError: (e: string) => {
        order.push("error");
        errors.push(e);
      },
      onClose: () => order.push("close"),
    };
    sse.streamRun({ prompt: "hi" }, h);
    await vi.waitFor(() => expect(order).toContain("close"));
    expect(errors).toEqual([api.UNAUTHORIZED_MESSAGE]);
    expect(order).toEqual(["error", "close"]);
    expect(api.unauthorized()).toBe(true);
  });

  it("test_stream_run_when_500_should_keep_existing_run_failed_message", async () => {
    const { sse } = await loadSse("");
    stubFetch(() => new Response("boom", { status: 500 }));
    const errors: string[] = [];
    let closedFlag = false;
    const h = {
      onEvent: () => {},
      onError: (e: string) => errors.push(e),
      onClose: () => {
        closedFlag = true;
      },
    };
    sse.streamRun({ prompt: "hi" }, h);
    await vi.waitFor(() => expect(closedFlag).toBe(true));
    expect(errors).toEqual(["run failed: 500 boom"]);
  });
});

describe("streamOrchestrate", () => {
  it("test_stream_orchestrate_when_called_should_post_orchestrate_with_token", async () => {
    const { sse } = await loadSse("abc");
    const f = stubFetch(() => sseResponse([]));
    const h: { onEvent: () => void; onClose?: () => void } = { onEvent: () => {} };
    const done = closed(h);
    sse.streamOrchestrate({ prompt: "p" }, h);
    await done;
    const [url, init] = f.mock.calls[0]!;
    expect(url).toBe("/orchestrate");
    expect(init?.method).toBe("POST");
    expect(init?.headers).toMatchObject({
      "content-type": "application/json",
      accept: "text/event-stream",
      authorization: "Bearer abc",
    });
  });

  it("test_stream_orchestrate_when_dry_run_should_append_query", async () => {
    const { sse } = await loadSse("");
    const f = stubFetch(() => sseResponse([]));
    const h: { onEvent: () => void; onClose?: () => void } = { onEvent: () => {} };
    const done = closed(h);
    sse.streamOrchestrate({ prompt: "p" }, h, { dryRun: true });
    await done;
    expect(f.mock.calls[0]![0]).toBe("/orchestrate?dry_run=true");
  });

  it("test_stream_orchestrate_when_401_should_report_unauthorized_message_then_close", async () => {
    const { sse, api } = await loadSse("");
    stubFetch(() => new Response("", { status: 401 }));
    const order: string[] = [];
    const errors: string[] = [];
    const h = {
      onEvent: () => {},
      onError: (e: string) => {
        order.push("error");
        errors.push(e);
      },
      onClose: () => order.push("close"),
    };
    sse.streamOrchestrate({ prompt: "p" }, h);
    await vi.waitFor(() => expect(order).toContain("close"));
    expect(errors).toEqual([api.UNAUTHORIZED_MESSAGE]);
    expect(order).toEqual(["error", "close"]);
    expect(api.unauthorized()).toBe(true);
  });
});
