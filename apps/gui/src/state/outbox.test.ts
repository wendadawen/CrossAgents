import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import type { CrossAgentsBridge } from "../bridge";
import { notifyHostScopeChange, resetHostScopeForTests } from "../lib/hostScope.ts";
import { onOutboxDelivered, sendMessage } from "./outbox.ts";

const g = globalThis as Record<string, unknown>;
g.__BUILD__ ??= { dev: false, target: "desktop" };
g.__MOCK__ ??= false;

beforeEach(() => {
  resetHostScopeForTests(false);
});

test("sendMessage before first host identity does not double-deliver when onSwitch adopts unscoped items", async () => {
  let sendCalls = 0;
  let resolveSend!: (body: string) => void;
  const sendPromise = new Promise<string>((r) => { resolveSend = r; });

  const bridge = {
    request: async (method: string, path: string) => {
      if (method === "POST" && path === "/v1/agents/a1/messages") {
        sendCalls += 1;
        const body = await sendPromise;
        return { status: 200, body };
      }
      return { status: 200, body: "{}" };
    },
    startEvents() {},
    onEvent: () => () => {},
    onStatus: () => () => {},
  } as unknown as CrossAgentsBridge;

  Object.defineProperty(globalThis, "window", { configurable: true, value: { crossagents: bridge } });
  const delivered: Array<{ agentId: string; messageId: string }> = [];
  const off = onOutboxDelivered((agentId, messageId) => delivered.push({ agentId, messageId }));
  try {
    // Host identity is not known yet (hostId === "")
    const pendingSend = sendMessage("a1", "hello");
    await Promise.resolve();
    assert.equal(sendCalls, 1);

    // First host identity arrives while deliver() is still in flight
    notifyHostScopeChange("host-a", ["host-a"]);
    await Promise.resolve();
    assert.equal(sendCalls, 1, "must not double-deliver an already in-flight message");

    resolveSend(JSON.stringify({ message_id: "m-1", steered: false }));
    await pendingSend;
    assert.deepEqual(delivered, [{ agentId: "a1", messageId: "m-1" }]);
  } finally {
    off();
    Reflect.deleteProperty(globalThis, "window");
  }
});
