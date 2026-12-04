import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { roundProgress } from "./runModel.ts";

const source = (file: string) => readFileSync(new URL(file, import.meta.url), "utf8");

test("round progress counts accepted tasks once, using durable status", () => {
  const merged = Array.from({ length: 12 }, () => ({ status: "merged" as const }));
  const tasks = [...merged, { status: "passed" }, { status: "running" }, { status: "failed" }, { status: "cancelled" }, { status: "pending" }] as const;
  assert.deepEqual(roundProgress(tasks, 42), { done: 12, total: 17, label: "12/17 完成" });
  assert.deepEqual(roundProgress([], 17), { done: 0, total: 17, label: "0/17 完成" });
  assert.deepEqual(roundProgress([], 0), { done: 0, total: 0, label: undefined });
});

test("side and header use one horizontal segment layout with no minimum segment width", () => {
  const panel = source("./RunSidePanel.tsx");
  const progress = source("./RunSideProgress.tsx");
  const css = source("./WorkSide.module.css");
  const session = source("./Session.module.css");
  assert.match(panel, /<Progress\b/);
  assert.equal((progress.match(/<ProgressSegments\b/g) ?? []).length, 2);
  assert.equal((progress.match(/<ProgressCount\b/g) ?? []).length, 2);
  assert.match(progress, /<ProgressSegments lines=\{lines\} linked\s*\/>/);
  assert.match(progress, /href=\{line\.href\}/);
  assert.doesNotMatch(panel + progress, /workNowSay|workProgN|workMini|styles\.ticks/);
  assert.doesNotMatch(session, /\.ticks\b/);
  const track = css.match(/\.progressSegments\s*\{([^}]*)\}/)?.[1] ?? "";
  assert.match(track, /display:\s*flex\b/);
  assert.match(track, /flex-wrap:\s*nowrap\b/);
  assert.match(track, /min-width:\s*0\b/);
  assert.match(track, /overflow:\s*hidden\b/);
  const segment = css.match(/\.progressSegment\s*\{([^}]*)\}/)?.[1] ?? "";
  assert.match(segment, /flex:\s*1\s+1\s+0\b/);
  assert.match(segment, /min-width:\s*0\b/);
  // The inset is proportional to each segment, so there are no fixed gutters to overflow.
  assert.doesNotMatch(track, /(?:column-)?gap\s*:/);
  assert.match(css, /\.progressSegment::before\s*\{[^}]*width:\s*calc\(100% - min\(var\(--space-0-5\), 25%\)\)/);
  assert.doesNotMatch(panel + progress, /style=\{\{/);
});
