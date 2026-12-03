import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { test } from "node:test";
import { downloadMedia } from "./media.ts";

type Request = { action: string; id?: string; name?: string; mime?: string; size?: number; offset?: number; data?: string };
function withNative(invoke: (request: Request) => unknown, body: () => Promise<void>) {
  return async () => {
    const windowDescriptor = Object.getOwnPropertyDescriptor(globalThis, "window");
    const targetDescriptor = Object.getOwnPropertyDescriptor(globalThis, "__TARGET__");
    Object.defineProperty(globalThis, "__TARGET__", { configurable: true, value: "android" });
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      value: { __TAURI__: { core: { invoke: async (command: string, args: { request: Request }) => {
        assert.equal(command, "media_save");
        return invoke(args.request);
      } } } },
    });
    try { await body(); } finally {
      if (windowDescriptor) Object.defineProperty(globalThis, "window", windowDescriptor);
      else Reflect.deleteProperty(globalThis, "window");
      if (targetDescriptor) Object.defineProperty(globalThis, "__TARGET__", targetDescriptor);
      else Reflect.deleteProperty(globalThis, "__TARGET__");
    }
  };
}

test("stages a 15 MiB Blob in bounded ordered native IPC chunks and waits for completion", async () => {
  const bytes = Buffer.alloc(15 * 1024 * 1024 + 7, Buffer.from([0, 127, 255]));
  const digest = createHash("sha256");
  let offset = 0;
  let finished = false;
  await withNative((request) => {
    if (request.action === "begin") {
      assert.equal(request.name, "报告.pdf");
      assert.equal(request.mime, "application/pdf");
      assert.equal(request.size, bytes.length);
      return { id: "save-1" };
    }
    assert.equal(request.id, "save-1");
    if (request.action === "append") {
      assert.equal(request.offset, offset);
      const decoded = Buffer.from(request.data!, "base64");
      assert.ok(decoded.length <= 256 * 1024);
      digest.update(decoded);
      offset += decoded.length;
      return null;
    }
    assert.equal(request.action, "finish");
    assert.equal(offset, bytes.length);
    finished = true;
    return { saved: true };
  }, async () => {
    const progress: number[] = [];
    const result = await downloadMedia(new Blob([new Uint8Array(bytes)], { type: "application/pdf" }), "报告.pdf", (got, total) => {
      assert.equal(total, bytes.length);
      progress.push(got);
    });
    assert.equal(result, "saved");
    assert.equal(finished, true);
    assert.equal(progress[0], 0);
    assert.equal(progress.at(-1), bytes.length);
    assert.equal(digest.digest("hex"), createHash("sha256").update(bytes).digest("hex"));
  })();
});

test("native save aborts the staging session on write failure", async () => {
  const actions: string[] = [];
  await withNative(request => {
    actions.push(request.action);
    if (request.action === "begin") return { id: "save-2" };
    if (request.action === "append") throw new Error("disk full");
    return null;
  }, async () => {
    await assert.rejects(downloadMedia(new Blob(["pdf"]), "report.pdf", () => {}), /disk full/);
    assert.deepEqual(actions, ["begin", "append", "abort"]);
  })();
});

test("native save reports a cancelled Android picker", withNative(request => request.action === "begin" ? { id: "save-3" } : request.action === "finish" ? { saved: false } : null, async () => {
  assert.equal(await downloadMedia(new Blob(["pdf"]), "report.pdf", () => {}), "cancelled");
}));
