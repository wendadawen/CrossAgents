import assert from "node:assert/strict";
import { test } from "node:test";
import { parseBlocks, parseInline, softBreaks, splitStableMarkdown } from "./markdown.ts";

test("a document's hard-wrapped lines join into one paragraph", () => {
  assert.equal(softBreaks("one line"), "one line");
  assert.equal(softBreaks("wrapped\n  here"), "wrapped here");
  assert.equal(softBreaks("中文换行\n接着写"), "中文换行接着写");
  assert.equal(softBreaks("中文 end\nnext"), "中文 end next");
  assert.equal(softBreaks("hard  \nbreak"), "hard\nbreak");
  assert.equal(softBreaks("hard\\\nbreak"), "hard\nbreak");
});

test("a bullet list with bold and code, like the model list in a reply", () => {
  const blocks = parseBlocks("我能确认的是：\n\n- **Fable 5.1**（`claude-fable-5-1`）\n- **Opus 5.5**（`claude-opus-5-5`）");
  assert.equal(blocks.length, 2);
  assert.deepEqual(blocks[0], { t: "p", text: "我能确认的是：" });
  const list = blocks[1];
  assert.equal(list.t, "list");
  if (list.t !== "list") return;
  assert.equal(list.ordered, false);
  assert.equal(list.items.length, 2);
  assert.deepEqual(parseInline(list.items[0].text), [
    { t: "strong", children: [{ t: "text", text: "Fable 5.1" }] },
    { t: "text", text: "（" },
    { t: "code", text: "claude-fable-5-1" },
    { t: "text", text: "）" },
  ]);
});

test("a list right after a paragraph line, without a blank line", () => {
  const blocks = parseBlocks("步骤：\n1. 拉代码\n2. 跑测试");
  assert.deepEqual(blocks.map((b) => b.t), ["p", "list"]);
  const list = blocks[1];
  if (list.t === "list") {
    assert.equal(list.ordered, true);
    assert.deepEqual(list.items.map((x) => x.text), ["拉代码", "跑测试"]);
  }
});

test("nested lists and numbered starts", () => {
  const [list] = parseBlocks("3. 外层\n   - 内层 a\n   - 内层 b\n4. 下一个");
  assert.equal(list.t, "list");
  if (list.t !== "list") return;
  assert.equal(list.start, 3);
  assert.equal(list.items.length, 2);
  const inner = list.items[0].children[0];
  assert.equal(inner.t, "list");
  if (inner.t === "list") assert.deepEqual(inner.items.map((x) => x.text), ["内层 a", "内层 b"]);
});

test("a longer fence holds a shorter one, and an info string does not close it", () => {
  const nested = parseBlocks("````markdown\n看这段：\n```text\nhello\n```\n````\n\n后面");
  assert.deepEqual(nested, [
    { t: "code", lang: "markdown", text: "看这段：\n```text\nhello\n```" },
    { t: "p", text: "后面" },
  ]);
  // Inside a ``` block, a ```text line is content, not a closer.
  assert.deepEqual(parseBlocks("```\na\n```text\nb\n```"), [{ t: "code", lang: "", text: "a\n```text\nb" }]);
  // Tildes and backticks do not close each other; extra info words are ignored for the language.
  assert.deepEqual(parseBlocks("~~~\n```\n~~~"), [{ t: "code", lang: "", text: "```" }]);
  assert.deepEqual(parseBlocks("```mermaid title=x\nflowchart TB\n```"), [{ t: "code", lang: "mermaid", text: "flowchart TB" }]);
  // An indented fence strips its own indentation from the body.
  assert.deepEqual(parseBlocks("  ```\n  x\n    y\n  ```"), [{ t: "code", lang: "", text: "x\n  y" }]);
});

test("headings, fences, quotes, rules and tables", () => {
  const blocks = parseBlocks("## 结论\n\n```rust\nfn main() {}\n```\n\n> 引用\n\n---\n\n| 模型 | 价格 |\n|:--|--:|\n| Haiku | 低 |");
  assert.deepEqual(blocks.map((b) => b.t), ["h", "code", "quote", "hr", "table"]);
  assert.deepEqual(blocks[1], { t: "code", lang: "rust", text: "fn main() {}" });
  const table = blocks[4];
  if (table.t === "table") {
    assert.deepEqual(table.head, ["模型", "价格"]);
    assert.deepEqual(table.align, ["left", "right"]);
    assert.deepEqual(table.rows, [["Haiku", "低"]]);
  }
});

test("GFM table escapes keep plain text and inline code in their five original columns", () => {
  const [table] = parseBlocks([
    "| Name | Plain | Code | Link | Media |",
    "| :-- | -- | :--: | --: | -- |",
    "| Example | A\\|B | `x\\|y` | [a\\|b](https://example.com) | ![c\\|d](demo.mp4) |",
    "| Next | **A\\|B** | `a\\|b` | [x](javascript:alert) | ![x](a.png) |",
  ].join("\n"));
  assert.equal(table.t, "table");
  if (table.t !== "table") return;
  assert.deepEqual(table.align, ["left", undefined, "center", "right", undefined]);
  assert.deepEqual(table.rows, [
    ["Example", "A|B", "`x|y`", "[a|b](https://example.com)", "![c|d](demo.mp4)"],
    ["Next", "**A|B**", "`a|b`", "[x](javascript:alert)", "![x](a.png)"],
  ]);
  assert.deepEqual(table.rows[0].map(parseInline), [
    [{ t: "text", text: "Example" }],
    [{ t: "text", text: "A|B" }],
    [{ t: "code", text: "x|y" }],
    [{ t: "link", href: "https://example.com", children: [{ t: "text", text: "a|b" }] }],
    [{ t: "media", kind: "video", alt: "c|d", path: "demo.mp4" }],
  ]);
  assert.deepEqual(table.rows[1].slice(1).map(parseInline), [
    [{ t: "strong", children: [{ t: "text", text: "A|B" }] }],
    [{ t: "code", text: "a|b" }],
    [{ t: "text", text: "[x](javascript:alert)" }],
    [{ t: "image", alt: "x", path: "a.png" }],
  ]);
});

test("table delimiters respect escaped edge pipes and backslash parity", () => {
  const [table] = parseBlocks([
    String.raw`\|left | right\|`,
    "--- | ---",
    String.raw`a\\| b\|`,
    "| " + String.raw`a\\\|b` + " | `" + String.raw`c\|d` + "` |",
    "|| empty |",
  ].join("\n"));
  assert.deepEqual(table, {
    t: "table", head: ["|left", "right|"], align: [undefined, undefined],
    rows: [[String.raw`a\\`, "b|"], [String.raw`a\\|b`, "`c|d`"], ["", "empty"]],
  });
  // Table processing removes the pipe escape inside code spans, but ordinary code is verbatim.
  assert.deepEqual(parseInline("`" + String.raw`c\|d` + "`"), [{ t: "code", text: String.raw`c\|d` }]);
});

test("GFM tables require equal header and delimiter widths and normalize every body row", () => {
  assert.deepEqual(parseBlocks("| A | B |\n| --- |\n| x | y |"), [
    { t: "p", text: "| A | B |\n| --- |\n| x | y |" },
  ]);
  assert.deepEqual(parseBlocks("A | B\n--- | --- | ---"), [
    { t: "p", text: "A | B\n--- | --- | ---" },
  ]);
  assert.deepEqual(parseBlocks("| A | B |\n| - | - |\n| x |\nsolo\n| y | z | surplus |\n# After | table"), [
    { t: "table", head: ["A", "B"], align: [undefined, undefined], rows: [["x", ""], ["solo", ""], ["y", "z"]] },
    { t: "h", level: 1, text: "After | table" },
  ]);
});

test("streamed table prefixes preserve row widths and share completed chunks with following prose", () => {
  const tableSource = "| Name | Code | Value |\n| --- | --- | --- |\n| row | `a\\|b` | c\\|d |\n| next | `x\\|y` | z |";
  const source = "Before\n\n" + tableSource + "\n\nAfter | prose";
  for (let end = 1; end <= source.length; end++) {
    const prefix = source.slice(0, end);
    const blocks = splitStableMarkdown(prefix).flatMap(parseBlocks);
    assert.deepEqual(blocks, parseBlocks(prefix), `stream prefix ${end}`);
    for (const block of blocks) {
      if (block.t === "table") {
        assert.equal(block.head.length, block.align.length);
        assert.ok(block.rows.every((row) => row.length === block.head.length), `stream prefix ${end}`);
      }
    }
  }
  const chunks = splitStableMarkdown(source);
  assert.deepEqual(chunks, ["Before", tableSource, "After | prose"]);
  assert.deepEqual(splitStableMarkdown(source + " continues").slice(0, -1), chunks.slice(0, -1));
});

test("inline: italic, strikethrough, safe links, snake_case stays text", () => {
  assert.deepEqual(parseInline("*斜体* ~~删除~~"), [
    { t: "em", children: [{ t: "text", text: "斜体" }] },
    { t: "text", text: " " },
    { t: "del", children: [{ t: "text", text: "删除" }] },
  ]);
  assert.deepEqual(parseInline("[文档](https://example.com)"), [{ t: "link", href: "https://example.com", children: [{ t: "text", text: "文档" }] }]);
  assert.deepEqual(parseInline("[x](javascript:alert(1))"), [{ t: "text", text: "[x](javascript:alert(1))" }]);
  assert.deepEqual(parseInline("call agent_list now"), [{ t: "text", text: "call agent_list now" }]);
  assert.deepEqual(parseInline("2 * 3 * 4"), [{ t: "text", text: "2 * 3 * 4" }]);
});

test("inline: images by local path or embedded; web addresses stay links; the rest stays text", () => {
  assert.deepEqual(parseInline("看 ![面板](C:/tmp/shot.png) 这里"), [
    { t: "text", text: "看 " },
    { t: "image", alt: "面板", path: "C:/tmp/shot.png" },
    { t: "text", text: " 这里" },
  ]);
  assert.deepEqual(parseInline("![](docs/a.png)"), [{ t: "image", alt: "", path: "docs/a.png" }]);
  assert.deepEqual(parseInline("![x](data:image/png;base64,YWJj)"), [{ t: "image", alt: "x", src: "data:image/png;base64,YWJj" }]);
  assert.deepEqual(parseInline("![x](https://a.test/b.png)"), [{ t: "link", href: "https://a.test/b.png", children: [{ t: "text", text: "x" }] }]);
  assert.deepEqual(parseInline("![x](javascript:alert)"), [{ t: "text", text: "![x](javascript:alert)" }]);
  assert.deepEqual(parseInline("`![x](a.png)`"), [{ t: "code", text: "![x](a.png)" }]);
});

test("inline: links to local files become file nodes, with their line", () => {
  assert.deepEqual(parseInline("见 [main.rs](crates/cli/src/main.rs:12)"), [
    { t: "text", text: "见 " },
    { t: "file", path: "crates/cli/src/main.rs", line: 12, children: [{ t: "text", text: "main.rs" }] },
  ]);
  assert.deepEqual(parseInline("[说明](docs/cli.md#L3)"), [{ t: "file", path: "docs/cli.md", line: 3, children: [{ t: "text", text: "说明" }] }]);
  assert.deepEqual(parseInline("[todo](C:/work/notes/todo.md)"), [{ t: "file", path: "C:/work/notes/todo.md", children: [{ t: "text", text: "todo" }] }]);
  assert.deepEqual(parseInline("[x](file:///etc/passwd)"), [{ t: "text", text: "[x](file:///etc/passwd)" }]);
  assert.deepEqual(parseInline("[x](vbscript:msgbox)"), [{ t: "text", text: "[x](vbscript:msgbox)" }]);
});

test("inline: audio, video, pdf and text embeds become media nodes", () => {
  assert.deepEqual(parseInline("听这段 ![TTS 语音](out/tts.mp3)"), [
    { t: "text", text: "听这段 " },
    { t: "media", kind: "audio", alt: "TTS 语音", path: "out/tts.mp3" },
  ]);
  assert.deepEqual(parseInline("点播 [演示录音](C:/tmp/voice.wav)"), [
    { t: "text", text: "点播 " },
    { t: "media", kind: "audio", alt: "演示录音", path: "C:/tmp/voice.wav" },
  ]);
  assert.deepEqual(parseInline("![演示](demo.mp4)"), [{ t: "media", kind: "video", alt: "演示", path: "demo.mp4" }]);
  assert.deepEqual(parseInline("![报告](docs/report.pdf)"), [{ t: "media", kind: "pdf", alt: "报告", path: "docs/report.pdf" }]);
  assert.deepEqual(parseInline("![摘要](summary.txt)"), [{ t: "media", kind: "text", alt: "摘要", path: "summary.txt" }]);
  assert.deepEqual(parseInline("![打包](dist/out.zip)"), [{ t: "media", kind: "file", alt: "打包", path: "dist/out.zip" }]);
});

test("blocks: display math with $$ ... $$ and \\[ ... \\]", () => {
  const sample = "计算如下：\n$$\n\\frac{128\\ \\text{GiB}}{2\\ \\text{MiB}}=65536\n$$\n单行：$$E = mc^2$$\n以及：\n\\[\n\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}\n\\]";
  assert.deepEqual(parseBlocks(sample), [
    { t: "p", text: "计算如下：" },
    { t: "math", text: "\\frac{128\\ \\text{GiB}}{2\\ \\text{MiB}}=65536" },
    { t: "p", text: "单行：$$E = mc^2$$\n以及：" },
    { t: "math", text: "\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}" },
  ]);
  assert.deepEqual(parseBlocks("$$E = mc^2$$"), [{ t: "math", text: "E = mc^2" }]);
  assert.deepEqual(parseBlocks("\\[a^2 + b^2 = c^2\\]"), [{ t: "math", text: "a^2 + b^2 = c^2" }]);
});

test("inline: $...$ and \\(...\\) math, while preserving currency and code", () => {
  assert.deepEqual(parseInline("面积 $S = \\pi r^2$ 和 \\(x_1 + x_2\\)"), [
    { t: "text", text: "面积 " },
    { t: "math", text: "S = \\pi r^2", display: false },
    { t: "text", text: " 和 " },
    { t: "math", text: "x_1 + x_2", display: false },
  ]);
  assert.deepEqual(parseInline("行内块公式 $$a/b$$ 结束"), [
    { t: "text", text: "行内块公式 " },
    { t: "math", text: "a/b", display: true },
    { t: "text", text: " 结束" },
  ]);
  assert.deepEqual(parseInline("价格 $100，范围 $5 到 $10，环境变量 $HOME"), [
    { t: "text", text: "价格 $100，范围 $5 到 $10，环境变量 $HOME" },
  ]);
  assert.deepEqual(parseInline("转义 \\$x+1\\$ 与代码 `$y+2$`"), [
    { t: "text", text: "转义 $x+1$ 与代码 " },
    { t: "code", text: "$y+2$" },
  ]);
});

test("splitStableMarkdown preserves block AST across fences, math, tables, and lists", () => {
  const md = [
    "# 标题",
    "",
    "第一段说明。",
    "",
    "```ts",
    "const a = 1;",
    "",
    "const b = 2;",
    "```",
    "",
    "$$",
    "\\frac{128\\ \\text{GiB}}{2\\ \\text{MiB}}=65536",
    "$$",
    "",
    "- 列表项 1",
    "",
    "  - 子项",
    "",
    "正在输出的新段落",
  ].join("\n");
  const chunks = splitStableMarkdown(md);
  assert.ok(chunks.length >= 4, `expected multiple chunks, got ${chunks.length}`);
  const merged = chunks.flatMap((c) => parseBlocks(c));
  assert.deepEqual(merged, parseBlocks(md));
  // Streaming more text into the last paragraph keeps all earlier chunks identical.
  const grown = splitStableMarkdown(md + "，继续补充更多字");
  assert.deepEqual(grown.slice(0, -1), chunks.slice(0, -1));
});
