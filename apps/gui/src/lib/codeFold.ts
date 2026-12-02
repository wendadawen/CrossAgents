// Pure multi-language code folding engine for CodePreview (Python/indent & brace languages).
// Zero React/DOM imports so it runs directly under `node --test`.

const INDENT_LANGS = new Set(["py", "yaml", "yml", "nim"]);
const PY_HEADER = /^(?:async\s+def|def|class)\b/;
const PY_BLOCK = /^(?:async\s+(?:def|for|with)|def|class|if|elif|else|for|while|try|except|finally|with|match|case)\b/;

function indentWidth(line: string): number {
  let n = 0;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (ch === " ") n += 1;
    else if (ch === "\t") n += 4;
    else break;
  }
  return n;
}

function computeIndentFolds(lines: readonly string[]): Map<number, number> {
  const ranges = new Map<number, number>();
  const indents = lines.map((l) => {
    const trimmed = l.trim();
    if (!trimmed || trimmed.startsWith("#")) return -1;
    return indentWidth(l);
  });

  for (let i = 0; i < lines.length; i++) {
    const baseIndent = indents[i];
    if (baseIndent < 0) continue;
    const trimmed = lines[i].trim();

    // Handle multi-line Python def/class signatures: find the closing `:` line at or after `i`.
    let headerEnd = i;
    if (PY_HEADER.test(trimmed) && !trimmed.endsWith(":")) {
      let depth = 0;
      let closed = false;
      for (let k = i; k < Math.min(lines.length, i + 25); k++) {
        const s = lines[k];
        for (let c = 0; c < s.length; c++) {
          const ch = s[c];
          if (ch === "#") break;
          if (ch === "(" || ch === "[" || ch === "{") depth++;
          else if (ch === ")" || ch === "]" || ch === "}") depth = Math.max(0, depth - 1);
        }
        const noComment = s.replace(/#.*$/, "").trimEnd();
        if (depth === 0 && noComment.endsWith(":")) {
          headerEnd = k;
          closed = true;
          break;
        }
      }
      if (!closed) continue;
    } else if (!PY_BLOCK.test(trimmed) && !trimmed.replace(/#.*$/, "").trimEnd().endsWith(":")) {
      continue;
    }

    // Find the last non-blank line whose indent is strictly deeper than `baseIndent`.
    let end = headerEnd;
    for (let j = headerEnd + 1; j < lines.length; j++) {
      const ind = indents[j];
      if (ind < 0) continue;
      if (ind <= baseIndent) break;
      end = j;
    }

    if (end > i) {
      ranges.set(i + 1, end + 1);
    }
  }
  return ranges;
}

function computeBraceFolds(lines: readonly string[]): Map<number, number> {
  const ranges = new Map<number, number>();
  const stack: number[] = [];
  let inBlockComment = false;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    let inQuote: string | null = null;
    for (let c = 0; c < line.length; c++) {
      const ch = line[c];
      const next = line[c + 1];

      if (inBlockComment) {
        if (ch === "*" && next === "/") {
          inBlockComment = false;
          c++;
        }
        continue;
      }
      if (inQuote) {
        if (ch === "\\") {
          c++;
        } else if (ch === inQuote) {
          inQuote = null;
        }
        continue;
      }
      if (ch === "/" && next === "/") break;
      if (ch === "/" && next === "*") {
        inBlockComment = true;
        c++;
        continue;
      }
      if (ch === '"' || ch === "'" || ch === "`") {
        inQuote = ch;
        continue;
      }
      if (ch === "{") {
        stack.push(i + 1);
      } else if (ch === "}" && stack.length > 0) {
        const start = stack.pop()!;
        const end = i + 1;
        if (end > start && !ranges.has(start)) {
          ranges.set(start, end);
        }
      }
    }
  }
  return ranges;
}

/** Computes 1-based `startLine -> endLine` foldable block ranges for syntax-highlighted code. */
export function computeFoldRanges(text: string, lang: string): Map<number, number> {
  if (!text) return new Map();
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  if (INDENT_LANGS.has(lang)) return computeIndentFolds(lines);
  return computeBraceFolds(lines);
}

/** Returns all 1-based line numbers hidden inside currently collapsed fold starts. */
export function hiddenLinesForFolds(
  foldedStarts: ReadonlySet<number>,
  ranges: ReadonlyMap<number, number>,
): Set<number> {
  const hidden = new Set<number>();
  for (const start of foldedStarts) {
    const end = ranges.get(start);
    if (!end || end <= start) continue;
    for (let ln = start + 1; ln <= end; ln++) {
      hidden.add(ln);
    }
  }
  return hidden;
}
