import assert from "node:assert/strict";
import { test } from "node:test";
import { createSseParser, DirectHttpTransport } from "./transport/directTransport.ts";

test("createSseParser frames \\n\\n events across chunks, joins multi-line data, and records id", () => {
  const parser = createSseParser();

  // Partial first frame with split CRLF and split multi-line data
  assert.deepEqual(parser.push(": keepalive\r\n\r\nid: 41\r"), []);
  assert.deepEqual(parser.push("\ndata: {\"line\":1,\r\ndata: \"part\":2}\r\n"), []);
  assert.equal(parser.getLastEventId(), undefined);

  // Frame delimiter arrives -> frame emitted with joined data and recorded id
  const f1 = parser.push("\r\nid: 42\ndata: {\"ok\":true}\n\n");
  assert.deepEqual(f1, [
    { id: "41", data: "{\"line\":1,\n\"part\":2}" },
    { id: "42", data: "{\"ok\":true}" },
  ]);
  assert.equal(parser.getLastEventId(), "42");

  // Comment-only or id-only frame updates id without emitting empty data
  assert.deepEqual(parser.push("id: 43\n\n"), []);
  assert.equal(parser.getLastEventId(), "43");
});

test("DirectHttpTransport subscribeEvents parses SSE frames, records id, and sends Last-Event-ID on reconnect", async () => {
  const origFetch = globalThis.fetch;
  const origNav = globalThis.navigator;
  Object.defineProperty(globalThis, "navigator", {
    value: { userAgent: "NodeTest" },
    configurable: true,
  });

  const requests: Array<{ url: string; headers: HeadersInit | undefined }> = [];
  let call = 0;
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    call++;
    requests.push({ url: String(input), headers: init?.headers });
    const encoder = new TextEncoder();
    const chunks =
      call === 1
        ? [encoder.encode("id: 99\ndata: {\"seq\":99,"), encoder.encode("\"type\":\"hub.started\"}\n\n")]
        : [encoder.encode("id: 100\ndata: {\"seq\":100}\n\n")];
    let idx = 0;
    const body = new ReadableStream<Uint8Array>({
      pull(controller) {
        if (idx < chunks.length) {
          controller.enqueue(chunks[idx++]);
        } else {
          controller.close();
        }
      },
    });
    return new Response(body, { status: 200 });
  }) as typeof fetch;

  try {
    const transport = new DirectHttpTransport({
      mode: "direct",
      baseUrl: "https://hub.example.test/",
      host: "Hub",
      deviceId: "dev-1",
      deviceName: "Phone",
      token: "tok",
      pairedAt: "2026-12-01T00:00:00Z",
    });

    const events1: string[] = [];
    await new Promise<void>((resolve) => {
      void transport.subscribeEvents(
        undefined,
        (raw) => events1.push(raw),
        () => resolve(),
      );
    });
    assert.deepEqual(events1, ['{"seq":99,"type":"hub.started"}']);
    assert.equal(transport.getLastEventId(), "99");

    const events2: string[] = [];
    await new Promise<void>((resolve) => {
      void transport.subscribeEvents(
        undefined,
        (raw) => events2.push(raw),
        () => resolve(),
      );
    });
    assert.deepEqual(events2, ['{"seq":100}']);
    assert.equal(transport.getLastEventId(), "100");
    assert.equal(requests[1]?.url, "https://hub.example.test/v1/events?since=99");
    assert.equal((requests[1]?.headers as Record<string, string>)["Last-Event-ID"], "99");
  } finally {
    globalThis.fetch = origFetch;
    Object.defineProperty(globalThis, "navigator", { value: origNav, configurable: true });
  }
});
