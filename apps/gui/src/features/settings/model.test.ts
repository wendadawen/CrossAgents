import assert from "node:assert/strict";
import { test } from "node:test";
import { previewOf, toNoteRows, type NoteInput } from "./model.ts";

const now = new Date("2026-11-30T12:00:00Z");
const note = (key: string, updated_at: string, extra: Partial<NoteInput> = {}): NoteInput => ({
  scope: "team", key, text: `# ${key}\n\n正文`, author: "a1", updated_at, ...extra,
});

test("team notes only, newest first, with the writer's name", () => {
  const rows = toNoteRows(
    [
      note("old", "2026-11-28T09:00:00Z"),
      note("run-only", "2026-11-30T11:59:00Z", { scope: "run" }),
      note("new", "2026-11-30T11:48:00Z", { author: "a2" }),
    ],
    (id) => (id === "a2" ? "Mia" : "Rex"),
    now,
  );
  assert.deepEqual(rows.map((r) => r.key), ["new", "old"]);
  assert.equal(rows[0].author, "Mia");
  assert.equal(rows[0].when, "12 分钟前");
  assert.equal(rows[1].author, "Rex");
});

test("the preview is the first line that says something, without Markdown marks", () => {
  assert.equal(previewOf("\n\n## 界面 v5 的规则\n正文"), "界面 v5 的规则");
  assert.equal(previewOf("- **不要**装软件"), "不要装软件");
  assert.equal(previewOf("```\ncode\n```"), "code");
  assert.equal(previewOf(""), "");
  assert.equal(previewOf("字".repeat(130)), `${"字".repeat(120)}…`);
});
