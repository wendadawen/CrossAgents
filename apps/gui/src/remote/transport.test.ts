import assert from "node:assert/strict";
import test from "node:test";
import { gzipSync } from "node:zlib";
import { HybridTransport } from "./transport/hybridTransport.ts";
import type { EventHandle, HttpMethod, HttpReply, HubTransport, TransportError } from "./transportContract.ts";
import { gunzipBase64 } from "./webrtc.ts";

class FakePrimaryTransport implements HubTransport {
  readonly mode = "iroh" as const;
  readonly connectedRelay = "https://usw1-1.relay.n0.iroh.link/";
  seenSince: Array<number | undefined> = [];
  nextReply: HttpReply = { status: 200, body: "{}" };
  private onErr: ((err: TransportError) => void) | null = null;
  private onEv: ((raw: string) => void) | null = null;

  async request(_method: HttpMethod, _path: string, _body?: unknown): Promise<HttpReply> {
    return this.nextReply;
  }

  async subscribeEvents(
    since: number | undefined,
    onEvent: (rawJson: string) => void,
    onError: (err: TransportError) => void,
  ): Promise<EventHandle> {
    this.seenSince.push(since);
    this.onEv = onEvent;
    this.onErr = onError;
    return { cancel: () => {} };
  }

  emitEvent(raw: string) {
    this.onEv?.(raw);
  }

  emitError(err: TransportError) {
    this.onErr?.(err);
  }

  isClosed(): boolean {
    return false;
  }

  async close(): Promise<void> {}
}

test("HybridTransport captures snapshot last_seq so reconnect avoids ?live=true race", async () => {
  const primary = new FakePrimaryTransport();
  const hybrid = new HybridTransport(primary);

  await hybrid.subscribeEvents(undefined, () => {}, () => {});
  assert.deepEqual(primary.seenSince, [undefined]);

  primary.nextReply = { status: 200, body: JSON.stringify({ last_seq: 42, turns: [] }) };
  await hybrid.request("GET", "/v1/agents/a1/transcript");

  // Re-subscribing even with since=undefined now resumes from captured snapshot seq 42.
  await hybrid.subscribeEvents(undefined, () => {}, () => {});
  assert.deepEqual(primary.seenSince, [undefined, 42]);

  primary.emitEvent(JSON.stringify({ seq: 49, type: "agent.updated" }));
  await hybrid.subscribeEvents(undefined, () => {}, () => {});
  assert.deepEqual(primary.seenSince, [undefined, 42, 49]);

  await hybrid.close();
});

test("WebRTC gzip base64 payload roundtrips through native DecompressionStream", async () => {
  const original = JSON.stringify({ ok: true, text: "你好 CrossAgents P2P 直连压缩测试".repeat(20) });
  const b64 = gzipSync(Buffer.from(original, "utf8")).toString("base64");
  const decoded = await gunzipBase64(b64);
  assert.equal(decoded, original);
});
