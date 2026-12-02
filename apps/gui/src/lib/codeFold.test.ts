import assert from "node:assert/strict";
import { test } from "node:test";
import { computeFoldRanges, hiddenLinesForFolds } from "./codeFold.ts";

test("computeFoldRanges folds Python classes, functions, and multiline signatures", () => {
  const py = [
    "class Logger:",
    "    def __init__(",
    "        self,",
    "        name: str,",
    "    ) -> None:",
    "        self.name = name",
    "        self.count = 0",
    "",
    "    async def flush(self):",
    "        if self.count > 0:",
    "            self.count = 0",
    "",
    "def top_level():",
    "    return 42",
  ].join("\n");

  const ranges = computeFoldRanges(py, "py");
  assert.equal(ranges.get(1), 11, "class Logger should fold lines 1..11");
  assert.equal(ranges.get(2), 7, "multiline def __init__ should fold lines 2..7");
  assert.equal(ranges.get(9), 11, "async def flush should fold lines 9..11");
  assert.equal(ranges.get(13), 14, "top_level should fold lines 13..14");
});

test("computeFoldRanges folds brace languages and ignores braces inside strings/comments", () => {
  const ts = [
    "export function greet(name: string) {",
    '  const fake = "not { a block";',
    "  // comment with {",
    "  if (name) {",
    "    return name;",
    "  }",
    "  return 'hi';",
    "}",
  ].join("\n");

  const ranges = computeFoldRanges(ts, "ts");
  assert.equal(ranges.get(1), 8);
  assert.equal(ranges.get(4), 6);
  assert.equal(ranges.has(2), false);
  assert.equal(ranges.has(3), false);
});

test("hiddenLinesForFolds hides interior lines of collapsed ranges", () => {
  const ranges = new Map<number, number>([
    [1, 5],
    [2, 4],
    [7, 9],
  ]);
  const hidden = hiddenLinesForFolds(new Set([2, 7]), ranges);
  assert.deepEqual([...hidden].sort((a, b) => a - b), [3, 4, 8, 9]);
});
