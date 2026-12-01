import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, lstatSync, readFileSync } from "node:fs";
import { dirname, extname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const srcDir = fileURLToPath(new URL("..", import.meta.url));
const repoRoot = resolve(srcDir, "../../..");
const SELF_REL_PATH = "apps/gui/src/lib/repoHygieneGuards.test.ts";

const REQUIRED_DOCS = [
  "docs/ARCHITECTURE.md",
  "docs/DEVELOPMENT.md",
  "docs/CLI-DRIVERS.md",
  "docs/SECURITY-MODEL.md",
] as const;

const REMOVED_DOCS = ["docs/accounts.md"] as const;

const COMMENT_SCAN_EXTENSIONS = new Set([".rs", ".ts", ".tsx", ".toml", ".yml", ".mjs"]);

const BINARY_EXTENSIONS = new Set([
  ".png",
  ".jpg",
  ".jpeg",
  ".gif",
  ".webp",
  ".ico",
  ".icns",
  ".woff",
  ".woff2",
  ".ttf",
  ".otf",
  ".wasm",
  ".zip",
  ".tar",
  ".gz",
]);

const LEAK_PATTERNS = [
  "iwiki.woa.com",
  "wendadawen · Tencent",
  "/Users/link",
  "Mac-Studio.local",
  "dev.crossagents.tauri-prototype",
  'RUSTC_WRAPPER = "sccache"',
] as const;

export interface CommentSpan {
  line: number;
  text: string;
}

function listTrackedFiles(): string[] {
  const raw = execFileSync("git", ["ls-files", "-z"], {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
  return raw
    .split("\0")
    .map((entry) => entry.replaceAll("\\", "/"))
    .filter((entry) => {
      if (!entry) return false;
      try {
        return lstatSync(join(repoRoot, entry)).isFile();
      } catch {
        return false;
      }
    });
}

function extractMarkdownLinks(markdown: string): string[] {
  // Strip fenced code blocks and inline code spans so literal examples are not checked as links.
  const withoutFences = markdown.replace(/```[\s\S]*?```|~~~[\s\S]*?~~~/g, (block) =>
    block.replace(/[^\n]/g, " "),
  );
  const withoutInlineCode = withoutFences.replace(/`[^`\n]+`/g, (span) => " ".repeat(span.length));
  const targets: string[] = [];
  for (const match of withoutInlineCode.matchAll(/!?\[[^\]]*\]\(([^)\n]+)\)/g)) {
    const rawTarget = match[1].trim();
    const unwrapped =
      rawTarget.startsWith("<") && rawTarget.endsWith(">")
        ? rawTarget.slice(1, -1).trim()
        : (rawTarget.split(/\s+/)[0] ?? "");
    if (
      !unwrapped ||
      unwrapped.startsWith("#") ||
      /^[a-z][a-z0-9+.-]*:/i.test(unwrapped)
    ) {
      continue;
    }
    const withoutAnchor = unwrapped.split("#")[0]?.split("?")[0] ?? "";
    if (withoutAnchor.length > 0) {
      targets.push(decodeURIComponent(withoutAnchor));
    }
  }
  return targets;
}

function rustRawStringOpen(src: string, index: number): { hashes: number; start: number } | null {
  const ch = src[index];
  let cursor = index;
  if (ch === "r") {
    if (index > 0 && /[A-Za-z0-9_]/.test(src[index - 1] ?? "")) return null;
    cursor += 1;
  } else if ((ch === "b" || ch === "c") && src[index + 1] === "r") {
    if (index > 0 && /[A-Za-z0-9_]/.test(src[index - 1] ?? "")) return null;
    cursor += 2;
  } else {
    return null;
  }
  let hashes = 0;
  while (src[cursor] === "#") {
    hashes += 1;
    cursor += 1;
  }
  if (src[cursor] !== '"') return null;
  return { hashes, start: cursor + 1 };
}

function skipRustCharLiteral(src: string, quoteIndex: number): number | null {
  const next = src[quoteIndex + 1];
  if (!next || next === "\n" || next === "\r") return null;
  if (next === "\\") {
    let i = quoteIndex + 2;
    if (src[i] === "x") {
      i += 3;
    } else if (src[i] === "u" && src[i + 1] === "{") {
      const endBrace = src.indexOf("}", i + 2);
      if (endBrace === -1) return null;
      i = endBrace + 1;
    } else {
      i += 1;
    }
    return src[i] === "'" ? i + 1 : null;
  }
  if (next !== "'" && src[quoteIndex + 2] === "'") {
    return quoteIndex + 3;
  }
  return null;
}

function skipQuoted(src: string, startQuoteIndex: number, quote: string): { end: number; newlines: number } {
  let i = startQuoteIndex + 1;
  let newlines = 0;
  while (i < src.length) {
    const ch = src[i];
    if (ch === "\\") {
      if (src[i + 1] === "\n") newlines += 1;
      i += 2;
      continue;
    }
    if (ch === "\n") newlines += 1;
    if (ch === quote) {
      return { end: i + 1, newlines };
    }
    i += 1;
  }
  return { end: src.length, newlines };
}

function canPrecedeRegex(prevToken: string): boolean {
  if (!prevToken) return true;
  if (/^[({\[:;,!?=+\-*%&|^~<>]$/.test(prevToken)) return true;
  return new Set([
    "return",
    "throw",
    "case",
    "default",
    "in",
    "of",
    "typeof",
    "void",
    "delete",
    "await",
    "yield",
    "else",
    "do",
    "=>",
  ]).has(prevToken);
}

function skipJsRegex(src: string, slashIndex: number): number | null {
  let i = slashIndex + 1;
  let inClass = false;
  while (i < src.length) {
    const ch = src[i];
    if (ch === "\n" || ch === "\r") return null;
    if (ch === "\\") {
      i += 2;
      continue;
    }
    if (ch === "[") {
      inClass = true;
    } else if (ch === "]" && inClass) {
      inClass = false;
    } else if (ch === "/" && !inClass) {
      i += 1;
      while (i < src.length && /[a-z]/i.test(src[i] ?? "")) i += 1;
      return i;
    }
    i += 1;
  }
  return null;
}

function extractCStyleComments(src: string, isRust: boolean): CommentSpan[] {
  const comments: CommentSpan[] = [];
  let i = 0;
  let line = 1;
  let prevToken = "";

  const scanTemplate = () => {
    i += 1;
    while (i < src.length) {
      const ch = src[i];
      if (ch === "\\") {
        if (src[i + 1] === "\n") line += 1;
        i += 2;
        continue;
      }
      if (ch === "\n") {
        line += 1;
        i += 1;
        continue;
      }
      if (ch === "`") {
        i += 1;
        prevToken = "`";
        return;
      }
      if (ch === "$" && src[i + 1] === "{") {
        i += 2;
        prevToken = "{";
        scanCode(true);
        continue;
      }
      i += 1;
    }
  };

  const scanCode = (stopOnCloseBrace: boolean) => {
    let braceDepth = 0;
    while (i < src.length) {
      const ch = src[i] ?? "";
      const next = src[i + 1] ?? "";

      if (ch === "\n") {
        line += 1;
        i += 1;
        continue;
      }
      if (/\s/.test(ch)) {
        i += 1;
        continue;
      }

      if (stopOnCloseBrace) {
        if (ch === "{") braceDepth += 1;
        else if (ch === "}") {
          if (braceDepth === 0) {
            i += 1;
            return;
          }
          braceDepth -= 1;
        }
      }

      if (ch === "/" && next === "/") {
        const startLine = line;
        const end = src.indexOf("\n", i + 2);
        const sliceEnd = end === -1 ? src.length : end;
        comments.push({ line: startLine, text: src.slice(i, sliceEnd) });
        i = sliceEnd;
        continue;
      }

      if (ch === "/" && next === "*") {
        const startLine = line;
        const start = i;
        i += 2;
        let depth = 1;
        while (i < src.length && depth > 0) {
          if (isRust && src[i] === "/" && src[i + 1] === "*") {
            depth += 1;
            i += 2;
          } else if (src[i] === "*" && src[i + 1] === "/") {
            depth -= 1;
            i += 2;
          } else {
            if (src[i] === "\n") line += 1;
            i += 1;
          }
        }
        comments.push({ line: startLine, text: src.slice(start, i) });
        continue;
      }

      if (isRust) {
        const rawOpen = rustRawStringOpen(src, i);
        if (rawOpen) {
          const closeSeq = `"${"#".repeat(rawOpen.hashes)}`;
          const closeIdx = src.indexOf(closeSeq, rawOpen.start);
          const end = closeIdx === -1 ? src.length : closeIdx + closeSeq.length;
          for (let k = rawOpen.start; k < end; k += 1) {
            if (src[k] === "\n") line += 1;
          }
          i = end;
          prevToken = '"';
          continue;
        }
        if (ch === "'") {
          const charEnd = skipRustCharLiteral(src, i);
          if (charEnd !== null) {
            i = charEnd;
            prevToken = "'";
            continue;
          }
        }
      }

      if (ch === '"') {
        const { end, newlines } = skipQuoted(src, i, '"');
        line += newlines;
        i = end;
        prevToken = '"';
        continue;
      }

      if (!isRust && ch === "'") {
        const { end, newlines } = skipQuoted(src, i, "'");
        line += newlines;
        i = end;
        prevToken = "'";
        continue;
      }

      if (!isRust && ch === "`") {
        scanTemplate();
        continue;
      }

      if (!isRust && ch === "/" && canPrecedeRegex(prevToken)) {
        const regexEnd = skipJsRegex(src, i);
        if (regexEnd !== null) {
          i = regexEnd;
          prevToken = "/";
          continue;
        }
      }

      if (/[A-Za-z0-9_$]/.test(ch)) {
        const start = i;
        i += 1;
        while (i < src.length && /[A-Za-z0-9_$]/.test(src[i] ?? "")) i += 1;
        prevToken = src.slice(start, i);
        continue;
      }

      if (ch === "=" && next === ">") {
        prevToken = "=>";
        i += 2;
        continue;
      }

      prevToken = ch;
      i += 1;
    }
  };

  scanCode(false);
  return comments;
}

function extractHashComments(src: string, isToml: boolean): CommentSpan[] {
  const comments: CommentSpan[] = [];
  let i = 0;
  let line = 1;
  while (i < src.length) {
    const ch = src[i] ?? "";
    if (ch === "\n") {
      line += 1;
      i += 1;
      continue;
    }
    if (isToml && (src.startsWith('"""', i) || src.startsWith("'''", i))) {
      const delim = src.slice(i, i + 3);
      i += 3;
      while (i < src.length) {
        if (delim === '"""' && src[i] === "\\") {
          if (src[i + 1] === "\n") line += 1;
          i += 2;
          continue;
        }
        if (src.startsWith(delim, i)) {
          i += 3;
          break;
        }
        if (src[i] === "\n") line += 1;
        i += 1;
      }
      continue;
    }
    if (ch === '"') {
      const { end, newlines } = skipQuoted(src, i, '"');
      line += newlines;
      i = end;
      continue;
    }
    if (ch === "'") {
      if (isToml) {
        const endQuote = src.indexOf("'", i + 1);
        const endLine = src.indexOf("\n", i + 1);
        const end =
          endQuote !== -1 && (endLine === -1 || endQuote < endLine)
            ? endQuote + 1
            : endLine === -1
              ? src.length
              : endLine;
        i = end;
      } else {
        i += 1;
        while (i < src.length) {
          if (src[i] === "'") {
            if (src[i + 1] === "'") {
              i += 2;
              continue;
            }
            i += 1;
            break;
          }
          if (src[i] === "\n") line += 1;
          i += 1;
        }
      }
      continue;
    }
    if (ch === "#") {
      const prev = i > 0 ? src[i - 1] : "\n";
      if (isToml || prev === "\n" || prev === "\r" || prev === " " || prev === "\t") {
        const end = src.indexOf("\n", i);
        const sliceEnd = end === -1 ? src.length : end;
        comments.push({ line, text: src.slice(i, sliceEnd) });
        i = sliceEnd;
        continue;
      }
    }
    i += 1;
  }
  return comments;
}

export function extractComments(source: string, filePath: string): CommentSpan[] {
  const ext = extname(filePath).toLowerCase();
  if (ext === ".rs") return extractCStyleComments(source, true);
  if (ext === ".ts" || ext === ".tsx" || ext === ".mjs") return extractCStyleComments(source, false);
  if (ext === ".toml") return extractHashComments(source, true);
  if (ext === ".yml") return extractHashComments(source, false);
  return [];
}

export function findBrokenDocRefsInComments(source: string, filePath: string): Array<{ line: number; docRef: string }> {
  const hits: Array<{ line: number; docRef: string }> = [];
  for (const span of extractComments(source, filePath)) {
    const lines = span.text.split(/\r?\n/);
    for (let offset = 0; offset < lines.length; offset += 1) {
      const lineText = lines[offset] ?? "";
      for (const match of lineText.matchAll(/(?<![A-Za-z0-9_./-])(docs\/[A-Za-z0-9_./-]+\.md)\b/g)) {
        const docRef = match[1];
        if (!docRef) continue;
        if (!existsSync(join(repoRoot, docRef))) {
          hits.push({ line: span.line + offset, docRef });
        }
      }
    }
  }
  return hits;
}

test("Parser unit tests: comment extractor ignores string fixtures and catches comment doc links", () => {
  const rustSample = [
    'const FIXTURE: &str = "docs/a.md";',
    'const RAW: &str = r#"docs/one.md"#;',
    "const QUOTE: char = '\"';",
    "fn lifetime<'a>(s: &'a str) -> &'a str { s }",
    "// real comment docs/missing-rust.md",
    "/* nested /* block */ docs/missing-block.md */",
  ].join("\n");
  assert.deepEqual(findBrokenDocRefsInComments(rustSample, "sample.rs"), [
    { line: 5, docRef: "docs/missing-rust.md" },
    { line: 6, docRef: "docs/missing-block.md" },
  ]);

  const tsSample = [
    'const a = "docs/a.md";',
    "const b = 'docs/two.md';",
    "const c = `docs/notes/new.md ${1 /* docs/missing-interp.md */}`;",
    "const re = /https?:\\/\\/example.com\\/docs\\/fake.md/;",
    "// valid ref docs/ARCHITECTURE.md and broken docs/missing-ts.md",
  ].join("\n");
  assert.deepEqual(findBrokenDocRefsInComments(tsSample, "sample.ts"), [
    { line: 3, docRef: "docs/missing-interp.md" },
    { line: 5, docRef: "docs/missing-ts.md" },
  ]);

  const tomlSample = [
    'path = "docs/migrate.md # not a comment"',
    "literal = 'docs/literal.md # also not a comment'",
    "# broken toml ref docs/missing-toml.md",
  ].join("\n");
  assert.deepEqual(findBrokenDocRefsInComments(tomlSample, "sample.toml"), [
    { line: 3, docRef: "docs/missing-toml.md" },
  ]);

  const ymlSample = [
    'url: "https://example.com/#docs/not-comment.md"',
    "tag: foo#docs/not-comment.md",
    "  # broken yml ref docs/missing-yml.md",
  ].join("\n");
  assert.deepEqual(findBrokenDocRefsInComments(ymlSample, "sample.yml"), [
    { line: 3, docRef: "docs/missing-yml.md" },
  ]);
});

test("Guard 1: required evergreen docs exist, docs/accounts.md is removed, and relative docs/*.md links resolve", () => {
  for (const rel of REQUIRED_DOCS) {
    assert.equal(existsSync(join(repoRoot, rel)), true, `missing required evergreen doc: ${rel}`);
  }
  for (const rel of REMOVED_DOCS) {
    assert.equal(existsSync(join(repoRoot, rel)), false, `legacy doc should be removed: ${rel}`);
  }

  const docFiles = new Set<string>(REQUIRED_DOCS);
  for (const tracked of listTrackedFiles()) {
    if (tracked.startsWith("docs/") && tracked.endsWith(".md")) {
      docFiles.add(tracked);
    }
  }

  const brokenLinks: string[] = [];
  for (const relDoc of [...docFiles].sort()) {
    const absDoc = join(repoRoot, relDoc);
    const content = readFileSync(absDoc, "utf8");
    for (const target of extractMarkdownLinks(content)) {
      const resolved = resolve(dirname(absDoc), target);
      if (!existsSync(resolved)) {
        brokenLinks.push(`${relDoc} -> ${target}`);
      }
    }
  }

  assert.deepEqual(brokenLinks, [], `broken relative markdown links in docs/: ${brokenLinks.join(", ")}`);
});

test("Guard 2: comments in tracked source/config files have zero broken docs/*.md references", () => {
  const brokenRefs: string[] = [];
  for (const rel of listTrackedFiles()) {
    if (rel === SELF_REL_PATH) continue;
    if (!COMMENT_SCAN_EXTENSIONS.has(extname(rel).toLowerCase())) continue;
    const content = readFileSync(join(repoRoot, rel), "utf8");
    for (const hit of findBrokenDocRefsInComments(content, rel)) {
      brokenRefs.push(`${rel}:${hit.line}: ${hit.docRef}`);
    }
  }
  assert.deepEqual(
    brokenRefs,
    [],
    `broken docs/*.md references found in comments:\n${brokenRefs.join("\n")}`,
  );
});

test("Guard 3: tracked source/config files contain zero personal, corporate, or prototype leaks", () => {
  const leakHits: string[] = [];
  for (const rel of listTrackedFiles()) {
    if (rel === SELF_REL_PATH) continue;
    if (BINARY_EXTENSIONS.has(extname(rel).toLowerCase())) continue;
    const content = readFileSync(join(repoRoot, rel), "utf8");
    const lines = content.split(/\r?\n/);
    for (let idx = 0; idx < lines.length; idx += 1) {
      const lineText = lines[idx] ?? "";
      for (const pattern of LEAK_PATTERNS) {
        if (lineText.includes(pattern)) {
          leakHits.push(`${rel}:${idx + 1}: ${pattern}`);
        }
      }
    }
  }
  assert.deepEqual(
    leakHits,
    [],
    `personal/corporate/prototype leaks found:\n${leakHits.join("\n")}`,
  );
});
