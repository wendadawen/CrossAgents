// The Markdown agents write, parsed into a small tree the GUI renders with React (no HTML
// strings, so nothing in a reply can inject markup). Covers what replies use: headings,
// paragraphs, fenced code, bullet and numbered lists (nested by indentation), quotes, rules,
// tables, and inline code, bold, italic, strikethrough and links. Pure; tested in
// markdown.test.ts.

import { fileLinkTarget } from "./filelinks.ts";
import { mediaKindOfPath } from "./attachments.ts";

export type InlineMediaKind = "audio" | "video" | "pdf" | "text" | "file";

export type Inline =
  | { t: "text"; text: string }
  | { t: "code"; text: string }
  | { t: "math"; text: string; display: boolean }
  | { t: "strong" | "em" | "del"; children: Inline[] }
  | { t: "link"; href: string; children: Inline[] }
  /** A link to a local file (relative to the reply's scope, or absolute); opens the viewer. */
  | { t: "file"; path: string; line?: number; children: Inline[] }
  /** `![alt](target)`: an embedded image, or a local file the hub is asked for. */
  | { t: "image"; alt: string; src?: string; path?: string }
  /** `![label](path)` (or `[label](audio/video)`): inline playable audio/video or previewable document. */
  | { t: "media"; kind: InlineMediaKind; alt: string; path: string }
  | { t: "br" };

export type ListItem = { text: string; children: Block[] };

export type Block =
  | { t: "p"; text: string }
  | { t: "h"; level: number; text: string }
  | { t: "code"; lang: string; text: string }
  | { t: "math"; text: string }
  | { t: "list"; ordered: boolean; start: number; items: ListItem[] }
  | { t: "quote"; blocks: Block[] }
  | { t: "hr" }
  | { t: "table"; head: string[]; align: ("left" | "center" | "right" | undefined)[]; rows: string[][] };

// Fences as in CommonMark: a run of 3+ backticks or tildes, then an info string whose first word
// is the language (a backtick fence's info string has no backtick). It closes only on a bare run
// of the same character at least as long, so ```` can hold a ```text block.
const FENCE = /^([ \t]*)(`{3,}|~{3,})[ \t]*([^`]*?)[ \t]*$|^([ \t]*)(~{3,})[ \t]*(.*?)[ \t]*$/;
const closesFence = (line: string, marker: string) => {
  const m = line.match(/^[ \t]*(`{3,}|~{3,})[ \t]*$/);
  return !!m && m[1][0] === marker[0] && m[1].length >= marker.length;
};
const HEADING = /^(#{1,6})\s+(.*?)\s*#*\s*$/;
const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
const QUOTE = /^\s*>\s?(.*)$/;
const TABLE_SEP = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;
const MATH_DOLLAR_OPEN = /^[ \t]*\$\$(.*)$/;
const MATH_BRACKET_OPEN = /^[ \t]*\\\[(.*)$/;
const MATH_DOLLAR_CLOSE = /^(.*?)\$\$[ \t]*$/;
const MATH_BRACKET_CLOSE = /^(.*?)\\\][ \t]*$/;

const indentOf = (s: string) => s.replace(/\t/g, "    ").length;
/** GFM escapes a table pipe at the block level, including in inline code. */
function cells(line: string): string[] {
  line = line.trim();
  const result: string[] = [];
  let cell = "";
  let cellStart = 0;
  let escaped = false;
  for (let i = 0; i < line.length; i++) {
    const char = line[i];
    if (char === "|" && !escaped) {
      if (i > 0) result.push(cell.trim());
      cell = "";
      cellStart = i + 1;
    } else {
      if (char === "|") cell = cell.slice(0, -1);
      cell += char;
    }
    escaped = char === "\\" && !escaped;
  }
  if (cellStart < line.length) result.push(cell.trim());
  return result;
}

function isTableRow(line: string): boolean {
  // GFM body rows can have a single cell without any pipes. A blank or another block ends the table.
  return !!line.trim() && !(
    FENCE.test(line) || MATH_DOLLAR_OPEN.test(line) || MATH_BRACKET_OPEN.test(line) ||
    HEADING.test(line) || RULE.test(line) || QUOTE.test(line) || ITEM.test(line)
  );
}

/** Block structure of `text`. */
export function parseBlocks(text: string): Block[] {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const blocks: Block[] = [];
  let i = 0;
  let para: string[] = [];
  const flush = () => {
    if (para.length) blocks.push({ t: "p", text: para.join("\n") });
    para = [];
  };

  while (i < lines.length) {
    const line = lines[i];
    const fence = line.match(FENCE);
    if (fence) {
      flush();
      const indent = fence[1] ?? fence[4];
      const marker = fence[2] ?? fence[5];
      const info = fence[3] ?? fence[6];
      const strip = new RegExp(`^[ \\t]{0,${indent.length}}`);
      const body: string[] = [];
      i++;
      while (i < lines.length && !closesFence(lines[i], marker)) body.push(lines[i++].replace(strip, ""));
      i++;
      blocks.push({ t: "code", lang: info.split(/\s+/)[0], text: body.join("\n") });
      continue;
    }
    const mathDollar = line.match(MATH_DOLLAR_OPEN);
    if (mathDollar) {
      flush();
      const rest = mathDollar[1];
      const sameLine = rest.match(MATH_DOLLAR_CLOSE);
      if (sameLine && rest.trim()) {
        blocks.push({ t: "math", text: sameLine[1].trim() });
        i++;
        continue;
      }
      const body: string[] = [];
      if (rest.trim()) body.push(rest);
      i++;
      while (i < lines.length) {
        const end = lines[i].match(MATH_DOLLAR_CLOSE);
        if (end) {
          if (end[1].trim()) body.push(end[1]);
          i++;
          break;
        }
        body.push(lines[i++]);
      }
      blocks.push({ t: "math", text: body.join("\n").trim() });
      continue;
    }
    const mathBracket = line.match(MATH_BRACKET_OPEN);
    if (mathBracket) {
      flush();
      const rest = mathBracket[1];
      const sameLine = rest.match(MATH_BRACKET_CLOSE);
      if (sameLine && rest.trim()) {
        blocks.push({ t: "math", text: sameLine[1].trim() });
        i++;
        continue;
      }
      const body: string[] = [];
      if (rest.trim()) body.push(rest);
      i++;
      while (i < lines.length) {
        const end = lines[i].match(MATH_BRACKET_CLOSE);
        if (end) {
          if (end[1].trim()) body.push(end[1]);
          i++;
          break;
        }
        body.push(lines[i++]);
      }
      blocks.push({ t: "math", text: body.join("\n").trim() });
      continue;
    }
    if (!line.trim()) {
      flush();
      i++;
      continue;
    }
    const heading = line.match(HEADING);
    if (heading) {
      flush();
      blocks.push({ t: "h", level: heading[1].length, text: heading[2] });
      i++;
      continue;
    }
    if (RULE.test(line)) {
      flush();
      blocks.push({ t: "hr" });
      i++;
      continue;
    }
    if (line.includes("|") && i + 1 < lines.length && TABLE_SEP.test(lines[i + 1])) {
      const head = cells(line);
      const delimiter = cells(lines[i + 1]);
      if (head.length === delimiter.length) {
        flush();
        const align = delimiter.map((c) => (c.startsWith(":") && c.endsWith(":") ? "center" : c.endsWith(":") ? "right" : c.startsWith(":") ? "left" : undefined));
        const rows: string[][] = [];
        i += 2;
        while (i < lines.length && isTableRow(lines[i])) {
          const row = cells(lines[i++]);
          rows.push(head.map((_, col) => row[col] ?? ""));
        }
        blocks.push({ t: "table", head, align, rows });
        continue;
      }
    }
    if (QUOTE.test(line)) {
      flush();
      const body: string[] = [];
      while (i < lines.length && QUOTE.test(lines[i])) body.push(lines[i++].match(QUOTE)![1]);
      blocks.push({ t: "quote", blocks: parseBlocks(body.join("\n")) });
      continue;
    }
    const item = line.match(ITEM);
    if (item) {
      flush();
      const [list, next] = parseList(lines, i);
      blocks.push(list);
      i = next;
      continue;
    }
    para.push(line);
    i++;
  }
  flush();
  return blocks;
}

/** A list starting at `start`: its items, with deeper-indented lines nested under them. */
function parseList(lines: string[], start: number): [Block, number] {
  const first = lines[start].match(ITEM)!;
  const base = indentOf(first[1]);
  const ordered = /\d/.test(first[2]);
  const items: ListItem[] = [];
  let i = start;
  while (i < lines.length) {
    const m = lines[i].match(ITEM);
    if (!m || indentOf(m[1]) !== base || /\d/.test(m[2]) !== ordered) break;
    const text = [m[3]];
    const nested: string[] = [];
    i++;
    // Continuation: lines indented past the marker, or blank lines followed by such lines.
    while (i < lines.length) {
      const l = lines[i];
      if (!l.trim()) {
        const after = lines.slice(i + 1).find((x) => x.trim());
        if (after !== undefined && indentOf(after.match(/^\s*/)![0]) > base) {
          nested.push("");
          i++;
          continue;
        }
        break;
      }
      const indent = indentOf(l.match(/^\s*/)![0]);
      if (indent <= base) break;
      if (!nested.length && !ITEM.test(l)) text.push(l.trim());
      else nested.push(l.slice(Math.min(l.length, base + 2)));
      i++;
    }
    items.push({ text: text.join("\n"), children: nested.length ? parseBlocks(nested.join("\n")) : [] });
  }
  return [{ t: "list", ordered, start: ordered ? parseInt(first[2], 10) : 1, items }, i];
}

/**
 * Splits Markdown into independent top-level block chunks so streaming replies can memoize
 * completed paragraphs, code fences, math blocks, tables, and lists without re-parsing them.
 */
export function splitStableMarkdown(text: string): string[] {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const chunks: string[] = [];
  let buf: string[] = [];
  let fenceMarker: string | null = null;
  let mathMarker: "$$" | "\\[" | null = null;

  const flush = () => {
    if (buf.length) chunks.push(buf.join("\n"));
    buf = [];
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (fenceMarker) {
      buf.push(line);
      if (closesFence(line, fenceMarker)) fenceMarker = null;
      continue;
    }
    if (mathMarker) {
      buf.push(line);
      if (mathMarker === "$$" ? MATH_DOLLAR_CLOSE.test(line) : MATH_BRACKET_CLOSE.test(line)) {
        mathMarker = null;
      }
      continue;
    }

    const fence = line.match(FENCE);
    if (fence) {
      fenceMarker = fence[2] ?? fence[5];
      buf.push(line);
      continue;
    }
    const mathDollar = line.match(MATH_DOLLAR_OPEN);
    if (mathDollar) {
      if (!(mathDollar[1].trim() && MATH_DOLLAR_CLOSE.test(mathDollar[1]))) mathMarker = "$$";
      buf.push(line);
      continue;
    }
    const mathBracket = line.match(MATH_BRACKET_OPEN);
    if (mathBracket) {
      if (!(mathBracket[1].trim() && MATH_BRACKET_CLOSE.test(mathBracket[1]))) mathMarker = "\\[";
      buf.push(line);
      continue;
    }

    if (!line.trim()) {
      let nextIdx = i + 1;
      while (nextIdx < lines.length && !lines[nextIdx].trim()) nextIdx++;
      if (nextIdx >= lines.length) {
        buf.push(line);
        continue;
      }
      const next = lines[nextIdx];
      // Indented lines after a blank line can belong to a preceding list item; keep together.
      if (indentOf(next.match(/^\s*/)![0]) > 0) {
        buf.push(line);
        continue;
      }
      flush();
      i = nextIdx - 1;
      continue;
    }

    buf.push(line);
  }
  flush();
  return chunks.length ? chunks : [""];
}

const CJK = /[　-鿿＀-￯]/;

/**
 * A document's hard-wrapped lines as one paragraph: a line break reads as a space (nothing
 * between Chinese characters), unless the line ends in two spaces or `\`. A reply's line breaks
 * are meant, so only documents go through this.
 */
export function softBreaks(text: string): string {
  return text.split("\n").reduce((out, line) => {
    const hard = out.match(/( {2,}|\\)$/);
    if (hard) return `${out.slice(0, -hard[0].length)}\n${line.trimStart()}`;
    const next = line.trimStart();
    return out + (CJK.test(out.slice(-1)) && CJK.test(next.charAt(0)) ? "" : " ") + next;
  });
}

const INLINE =
  /(`+)([\s\S]*?[^`])\1(?!`)|\\(\$)|\$\$(?!\$)([\s\S]+?)\$\$(?!\$)|\\\[([\s\S]+?)\\\]|\\\(([\s\S]+?)\\\)|\$(?!\$|\s)((?:\\.|[^$\n])+?)(?<!\s|\\)\$(?!\d|\$)|\*\*([\s\S]+?)\*\*|__([\s\S]+?)__|~~([\s\S]+?)~~|\*([^\s*](?:[\s\S]*?[^\s*])?)\*|(?<![\w])_([^\s_](?:[\s\S]*?[^\s_])?)_(?![\w])|!\[([^\]]*)\]\(([^)\s]+)\)|\[([^\]]+)\]\(([^)\s]+)\)|\n/;

/** An embedded media or image reference; web addresses stay links since the page loads no remote media. */
function imageNode(alt: string, target: string, all: string): Inline {
  if (/^data:image\/[a-z0-9.+-]+;base64,/i.test(target)) return { t: "image", alt, src: target };
  if (/^https?:/i.test(target)) return { t: "link", href: target, children: [{ t: "text", text: alt || target }] };
  const file = fileLinkTarget(target);
  if (!file) return { t: "text", text: all };
  const kind = mediaKindOfPath(file.path);
  if (kind && kind !== "image") return { t: "media", kind, alt, path: file.path };
  return { t: "image", alt, path: file.path };
}

/** Inline spans of `text`. Links keep only http(s) and mailto targets and local files; others stay text. */
export function parseInline(text: string): Inline[] {
  const out: Inline[] = [];
  let rest = text;
  while (rest) {
    const m = rest.match(INLINE);
    if (!m || m.index === undefined) {
      out.push({ t: "text", text: rest });
      break;
    }
    if (m.index > 0) out.push({ t: "text", text: rest.slice(0, m.index) });
    const [
      all,
      ,
      code,
      escapedDollar,
      displayMathDollar,
      displayMathBracket,
      inlineMathParen,
      inlineMathDollar,
      strong,
      strong2,
      del,
      em,
      em2,
      imageAlt,
      imageTarget,
      label,
      href,
    ] = m;
    if (imageTarget !== undefined) out.push(imageNode(imageAlt, imageTarget, all));
    else if (code !== undefined) out.push({ t: "code", text: code.trim() });
    else if (escapedDollar !== undefined) out.push({ t: "text", text: escapedDollar });
    else if (displayMathDollar !== undefined) out.push({ t: "math", text: displayMathDollar.trim(), display: true });
    else if (displayMathBracket !== undefined) out.push({ t: "math", text: displayMathBracket.trim(), display: true });
    else if (inlineMathParen !== undefined) out.push({ t: "math", text: inlineMathParen.trim(), display: false });
    else if (inlineMathDollar !== undefined) out.push({ t: "math", text: inlineMathDollar.trim(), display: false });
    else if (strong !== undefined || strong2 !== undefined) out.push({ t: "strong", children: parseInline(strong ?? strong2) });
    else if (del !== undefined) out.push({ t: "del", children: parseInline(del) });
    else if (em !== undefined || em2 !== undefined) out.push({ t: "em", children: parseInline(em ?? em2) });
    else if (label !== undefined) {
      if (/^(https?:|mailto:)/i.test(href)) out.push({ t: "link", href, children: parseInline(label) });
      else {
        const file = fileLinkTarget(href);
        if (file) {
          const kind = !file.line ? mediaKindOfPath(file.path) : undefined;
          if (kind === "audio" || kind === "video") {
            out.push({ t: "media", kind, alt: label, path: file.path });
          } else {
            out.push(
              file.line
                ? { t: "file", path: file.path, line: file.line, children: parseInline(label) }
                : { t: "file", path: file.path, children: parseInline(label) },
            );
          }
        } else out.push({ t: "text", text: all });
      }
    } else out.push({ t: "br" });
    rest = rest.slice(m.index + all.length);
  }
  // Merge neighbouring text runs.
  return out.reduce<Inline[]>((acc, x) => {
    const last = acc[acc.length - 1];
    if (x.t === "text" && last?.t === "text") last.text += x.text;
    else acc.push(x);
    return acc;
  }, []);
}
