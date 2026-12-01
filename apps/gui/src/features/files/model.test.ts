import assert from "node:assert/strict";
import { test } from "node:test";
import type { FileContentResponse } from "@bindings/FileContentResponse";
import {
  addTab,
  closeTabState,
  formatBytes,
  loadedOf,
  parentDirs,
  rootLabel,
  scopeLabel,
} from "./model.ts";

test("scopeLabel describes each FileScope variant in Chinese", () => {
  assert.equal(scopeLabel({ kind: "agent", agent: "a1" }), "会话工作目录");
  assert.equal(scopeLabel({ kind: "run", run: "r1" }), "这一轮的集成分支");
  assert.equal(scopeLabel({ kind: "task", run: "r1", task: "t1" }), "任务工作树");
});

test("formatBytes formats bytes, KB and MB", () => {
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(2048), "2.0 KB");
  assert.equal(formatBytes(5 * 1024 * 1024), "5.0 MB");
});

test("parentDirs returns incremental ancestor folders", () => {
  assert.deepEqual(parentDirs("README.md"), []);
  assert.deepEqual(parentDirs("apps/gui/src/App.tsx"), [
    "apps",
    "apps/gui",
    "apps/gui/src",
  ]);
});

test("loadedOf filters null, loading and error file states", () => {
  const ok: FileContentResponse = { path: "a.ts", abs_path: "/tmp/a.ts", size: 10, binary: false, truncated: false, text: "hi" };
  assert.equal(loadedOf(null), null);
  assert.equal(loadedOf("loading"), null);
  assert.equal(loadedOf({ error: "boom" }), null);
  assert.equal(loadedOf(ok), ok);
});

test("rootLabel extracts final segment across POSIX and Windows separators", () => {
  assert.equal(rootLabel("/Users/dev/CrossAgents/"), "CrossAgents");
  assert.equal(rootLabel("C:\\work\\repo\\"), "repo");
  assert.equal(rootLabel(""), "文件");
});

test("addTab deduplicates and closeTabState picks adjacent tab", () => {
  assert.deepEqual(addTab(["a.ts", "b.ts"], "a.ts"), ["a.ts", "b.ts"]);
  assert.deepEqual(addTab(["a.ts"], "b.ts"), ["a.ts", "b.ts"]);

  assert.deepEqual(closeTabState(["a.ts", "b.ts", "c.ts"], "b.ts", "b.ts"), {
    tabs: ["a.ts", "c.ts"],
    active: "c.ts",
  });
  assert.deepEqual(closeTabState(["a.ts", "b.ts"], "b.ts", "b.ts"), {
    tabs: ["a.ts"],
    active: "a.ts",
  });
  assert.deepEqual(closeTabState(["a.ts"], "a.ts", "a.ts"), {
    tabs: [],
    active: null,
  });
  assert.deepEqual(closeTabState(["a.ts", "b.ts"], "a.ts", "b.ts"), {
    tabs: ["a.ts"],
    active: "a.ts",
  });
});
