import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { activeTurnDiffState, turnDiffKey } from "../../lib/diff.ts";

test("activeTurnDiffState hides previous turn diff or error while new turn loads", () => {
  const k1 = turnDiffKey("turn-1", { files: [{ path: "a.ts", added: 1, removed: 0 }], added: 1, removed: 0 });
  const k2 = turnDiffKey("turn-2", { files: [{ path: "b.ts", added: 2, removed: 1 }], added: 2, removed: 1 });

  const loadedTurn1 = { key: k1, data: { diff: "diff --git a/a.ts b/a.ts" } };
  assert.equal(activeTurnDiffState(loadedTurn1, k1), loadedTurn1);
  assert.equal(activeTurnDiffState(loadedTurn1, k2), undefined);

  const erroredTurn1 = { key: k1, error: "failed" };
  assert.equal(activeTurnDiffState(erroredTurn1, k2), undefined);
});

test("Commit graph gates TurnDiff rendering on activeTurnDiffState / state?.key === key", () => {
  const src = readFileSync(fileURLToPath(new URL("../../views/widgets/useCommitGraph.ts", import.meta.url)), "utf8");
  assert.equal(src.includes("activeTurnDiffState(state, key)"), true);
});
