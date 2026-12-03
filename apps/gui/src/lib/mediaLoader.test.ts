import assert from "node:assert/strict";
import { test } from "node:test";
import { loadAgentMedia, loadAttachmentBlob, getCachedMedia, mediaCacheKey } from "./mediaLoader.ts";
import { notifyHostScopeChange } from "./hostScope.ts";

function withChunks(chunks: object[], run: () => Promise<void>) {
  return async () => {
    const original = globalThis.fetch;
    globalThis.fetch = async () => new Response(JSON.stringify(chunks.shift()), { status: 200 });
    try { await run(); } finally { globalThis.fetch = original; }
  };
}

const media = { name: "report.pdf", mime: "application/pdf", kind: "pdf", size: 8, offset: 0 };

test("rejects a truncated media response even when the Hub claims EOF", withChunks([
  { ...media, data: btoa("%PDF"), eof: true },
], async () => {
  await assert.rejects(loadAgentMedia("red-test", "truncated.pdf"));
}));

test("rejects a chunk at an unexpected offset", withChunks([
  { ...media, data: btoa("%PDF"), eof: false },
  { ...media, offset: 0, data: btoa("-abc"), eof: true },
], async () => {
  await assert.rejects(loadAgentMedia("red-test", "bad-offset.pdf"));
}));

test("assembles attachments and reports actual bytes", withChunks([
  { mime: "application/pdf", size: 8, offset: 0, data: btoa("%PDF"), eof: false },
  { mime: "application/pdf", size: 8, offset: 4, data: btoa("-abc"), eof: true },
], async () => {
  const progress: number[] = [];
  const loaded = await loadAttachmentBlob("red-test", "complete", "report.pdf", "application/pdf", (got) => progress.push(got));
  assert.equal(await loaded.blob.text(), "%PDF-abc");
  assert.equal(loaded.size, 8);
  assert.deepEqual(progress, [4, 8]);
}));


test("rejects a changed host during a chunk read and never caches its bytes on the new host", async () => {
  const original = globalThis.fetch;
  notifyHostScopeChange("media-host-a");
  const key = mediaCacheKey("scope-agent", "report.pdf");
  globalThis.fetch = async () => {
    notifyHostScopeChange("media-host-b");
    return new Response(JSON.stringify({ ...media, data: btoa("%PDF-abc"), eof: true }));
  };
  try {
    await assert.rejects(loadAgentMedia("scope-agent", "report.pdf"), /Hub 已切换/);
    assert.equal(getCachedMedia(key), undefined);
    assert.equal(getCachedMedia(mediaCacheKey("scope-agent", "report.pdf")), undefined);
  } finally { globalThis.fetch = original; }
});

test("concurrent readers share progress from the same transfer", async () => {
  const original = globalThis.fetch;
  let fetches = 0;
  globalThis.fetch = async () => {
    const offset = fetches++ * 4;
    return new Response(JSON.stringify({ ...media, offset, data: btoa(offset ? "-abc" : "%PDF"), eof: offset === 4 }));
  };
  try {
    const first: number[] = [];
    const second: number[] = [];
    const [a, b] = await Promise.all([
      loadAgentMedia("progress-agent", "report.pdf", n => first.push(n)),
      loadAgentMedia("progress-agent", "report.pdf", n => second.push(n)),
    ]);
    assert.equal(a, b);
    assert.equal(fetches, 2);
    assert.deepEqual(first, [4, 8]);
    assert.deepEqual(second, first);
  } finally { globalThis.fetch = original; }
});
