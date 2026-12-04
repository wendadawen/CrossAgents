import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (file: string) => readFileSync(new URL(`../../views/widgets/${file}`, import.meta.url), "utf8");

test("the graph fetches immutable diffs by selected commit and repository scope", () => {
  const hook = read("useCommitGraph.ts");
  assert.match(hook, /api\.runCommitDiff\(scope\.run, sha\)/);
  assert.match(hook, /api\.agentCommitDiff\(scope\.agent, sha\)/);
  assert.match(hook, /\[scope\.kind, key, sha\]/);
  assert.doesNotMatch(hook, /useGraphTurns|useTurnDiff|api\.turnDiff|api\.runDiff|useSession/);
  const graph = read("commitgraph.tsx");
  // useHubData intentionally retains data during revalidation. A new selection must
  // mount a fresh diff so the previous commit's files or error cannot flash under its SHA.
  assert.match(graph, /<CommitDiff\s+key=\{picked\}[^>]*sha=\{picked\}/);
  assert.match(graph, /useCommitDiff\(scope, sha\)/);
  assert.match(graph, /parseDiff\(changes\.data\.diff\)/);
});
