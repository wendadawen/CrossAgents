import assert from "node:assert/strict";
import { test } from "node:test";
import type { FileContentResponse } from "@bindings/FileContentResponse";
import { createKeyedSeqGuard, createRetryingLoader, splitFilePath } from "./helpers.ts";
import {
  addTab,
  closeTabState,
  formatBytes,
  loadedOf,
  parentDirs,
  scopeWorkspacePath,
  scopeLabel,
} from "./model.ts";

test("scopeLabel describes each FileScope variant in Chinese", () => {
  assert.equal(scopeLabel({ kind: "agent", agent: "a1" }), "会话工作目录");
  assert.equal(scopeLabel({ kind: "run", run: "r1" }), "当前集成分支");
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

test("file scope labels use the owning project for both integration and task worktrees", () => {
  const repo = "/Users/dev/Projects/CrossAgents";
  const run = { id: "run", repo };
  const agent = { id: "lead", home: repo, cwd: "/Users/dev/.crossagents/worktrees/a9b4dc52/integration", name: "Lead" };
  const taskAgent = { ...agent, cwd: "/Users/dev/.crossagents/worktrees/a9b4dc52/task-files" };
  assert.equal(scopeWorkspacePath({ kind: "agent", agent: "lead" }, agent, undefined), repo);
  assert.equal(scopeWorkspacePath({ kind: "agent", agent: "lead" }, taskAgent, undefined), repo);
  assert.equal(scopeWorkspacePath({ kind: "run", run: "run" }, undefined, run), repo);
  assert.equal(scopeWorkspacePath({ kind: "task", run: "run", task: "task-files" }, undefined, run), repo);
  assert.equal(scopeWorkspacePath({ kind: "run", run: "next" }, agent, run), undefined);
  assert.equal(scopeWorkspacePath({ kind: "agent", agent: "next" }, agent, run), undefined);
  assert.equal(scopeWorkspacePath({ kind: "run", run: "run" }, undefined, { ...run, repo: "/projects/integration" }), "/projects/integration");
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

test("splitFilePath and parentDirs handle POSIX and Windows nested paths", () => {
  assert.deepEqual(splitFilePath("apps/gui/src/App.tsx"), ["apps", "gui", "src", "App.tsx"]);
  assert.deepEqual(splitFilePath("apps\\gui\\src\\App.tsx"), ["apps", "gui", "src", "App.tsx"]);
  assert.deepEqual(parentDirs("apps\\gui\\src\\App.tsx"), ["apps", "apps/gui", "apps/gui/src"]);
});

test("createKeyedSeqGuard drops stale per-dir and cross-epoch responses", () => {
  const guard = createKeyedSeqGuard();
  const t1 = guard.next("src");
  const t2 = guard.next("src");
  assert.equal(guard.isCurrent(t1, "src"), false);
  assert.equal(guard.isCurrent(t2, "src"), true);

  guard.resetEpoch();
  assert.equal(guard.isCurrent(t2, "src"), false);
});

test("createRetryingLoader does not cache rejected fetches and caches successes", async () => {
  let calls = 0;
  const loader = createRetryingLoader(async () => {
    calls++;
    if (calls === 1) throw new Error("temporary failure");
    return [{ id: "vscode", label: "VS Code" }];
  });
  const fallback = [{ id: "default", label: "默认程序" }];

  assert.deepEqual(await loader.load(fallback), fallback);
  assert.equal(loader.getCached(), null);

  assert.deepEqual(await loader.load(fallback), [{ id: "vscode", label: "VS Code" }]);
  assert.deepEqual(loader.getCached(), [{ id: "vscode", label: "VS Code" }]);
  assert.equal(calls, 2);

  await loader.load(fallback);
  assert.equal(calls, 2);
});
