import { existsSync, readdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const DEFAULT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

/** Recursively walks `dir` returning repo-relative POSIX paths matching `pred`. */
export function walkFiles(root, relDir, pred) {
  const start = resolve(root, relDir);
  if (!existsSync(start)) return [];
  const out = [];
  const visit = (absDir, curRel) => {
    for (const entry of readdirSync(absDir, { withFileTypes: true })) {
      const nextRel = curRel ? `${curRel}/${entry.name}` : entry.name;
      const nextAbs = resolve(absDir, entry.name);
      if (entry.isDirectory()) {
        if (entry.name === "node_modules" || entry.name === "target" || entry.name.startsWith(".")) continue;
        visit(nextAbs, nextRel);
      } else if (!pred || pred(nextRel)) {
        out.push(nextRel);
      }
    }
  };
  visit(start, relDir);
  return out.sort();
}

export function isRustTestFile(rel) {
  return (
    /\/tests\//.test(rel) ||
    /\/tests\.rs$/.test(rel) ||
    /\/tests_[^/]+\.rs$/.test(rel)
  );
}

function skipRustNonCode(src, i) {
  const n = src.length;
  const ch = src[i];
  const next = src[i + 1];
  if (ch === "/" && next === "/") {
    let j = i + 2;
    while (j < n && src[j] !== "\n") j++;
    return j;
  }
  if (ch === "/" && next === "*") {
    let depth = 1;
    let j = i + 2;
    while (j < n && depth > 0) {
      if (src[j] === "/" && src[j + 1] === "*") {
        depth++;
        j += 2;
      } else if (src[j] === "*" && src[j + 1] === "/") {
        depth--;
        j += 2;
      } else {
        j++;
      }
    }
    return j;
  }
  if (ch === "r" && (next === '"' || next === "#")) {
    let j = i + 1;
    while (j < n && src[j] === "#") j++;
    if (src[j] === '"') {
      const endSeq = `"${"#".repeat(j - (i + 1))}`;
      const endIdx = src.indexOf(endSeq, j + 1);
      if (endIdx !== -1) return endIdx + endSeq.length;
    }
  }
  if (ch === '"') {
    let j = i + 1;
    while (j < n) {
      if (src[j] === "\\" && j + 1 < n) {
        j += 2;
        continue;
      }
      j++;
      if (src[j - 1] === '"') break;
    }
    return j;
  }
  if (ch === "'") {
    if (next === "\\") {
      let j = i + 2;
      while (j < n && src[j] !== "'" && src[j] !== "\n" && j - i < 12) j++;
      if (src[j] === "'") return j + 1;
    } else if (next && next !== "\n" && src[i + 2] === "'") {
      return i + 3;
    }
  }
  return -1;
}

function skipAttrAndWs(src, idx) {
  const n = src.length;
  let j = idx;
  while (j < n) {
    while (j < n && /\s/.test(src[j])) j++;
    if (src[j] === "/") {
      const sk = skipRustNonCode(src, j);
      if (sk !== -1) {
        j = sk;
        continue;
      }
    }
    if (src[j] === "#" && src[j + 1] === "[") {
      let depth = 1;
      j += 2;
      while (j < n && depth > 0) {
        const sk = skipRustNonCode(src, j);
        if (sk !== -1) {
          j = sk;
          continue;
        }
        if (src[j] === "[") depth++;
        else if (src[j] === "]") depth--;
        j++;
      }
      continue;
    }
    break;
  }
  return j;
}

function findCfgTestItemEnd(src, itemStart) {
  const n = src.length;
  const head = src.slice(itemStart, itemStart + 64);
  const isUse = /^(?:pub(?:\s*\([^)]*\))?\s+)?use\b/.test(head);
  let j = itemStart;
  let parens = 0;
  let brackets = 0;
  let braces = 0;
  let angles = 0;
  let seenBrace = false;

  while (j < n) {
    const sk = skipRustNonCode(src, j);
    if (sk !== -1) {
      j = sk;
      continue;
    }
    const ch = src[j];
    if (ch === "(") parens++;
    else if (ch === ")") parens = Math.max(0, parens - 1);
    else if (ch === "[") brackets++;
    else if (ch === "]") brackets = Math.max(0, brackets - 1);
    else if (ch === "<" && parens === 0 && brackets === 0 && braces === 0 && src[j - 1] !== "<" && src[j + 1] !== "<" && src[j + 1] !== "=") {
      angles++;
    } else if (ch === ">" && parens === 0 && brackets === 0 && braces === 0 && angles > 0 && src[j - 1] !== "-" && src[j - 1] !== "=" && src[j + 1] !== "=") {
      angles--;
    } else if (ch === "{") {
      braces++;
      seenBrace = true;
    } else if (ch === "}") {
      if (braces === 0 && parens === 0 && brackets === 0) {
        return j;
      }
      braces--;
      if (braces === 0 && parens === 0 && brackets === 0 && !isUse) {
        let k = j + 1;
        while (k < n) {
          while (k < n && /\s/.test(src[k])) k++;
          const cmt = src[k] === "/" ? skipRustNonCode(src, k) : -1;
          if (cmt !== -1) {
            k = cmt;
            continue;
          }
          break;
        }
        if (/^else\b/.test(src.slice(k))) {
          j = k + 4;
          continue;
        }
        return j + 1;
      }
    } else if (parens === 0 && brackets === 0 && braces === 0 && angles === 0) {
      if (ch === ";") return j + 1;
      if (ch === "," && !seenBrace && !isUse) return j + 1;
    }
    j++;
  }
  return n;
}

/** Strips all `#[cfg(test)]` items/blocks (brace-aware) while preserving production code and line numbers. */
export function rustProdCode(src) {
  let out = "";
  let i = 0;
  const n = src.length;
  const cfgTestRe = /^#\[\s*cfg\s*\(\s*(?:test|all\s*\([^)]*\btest\b[^)]*\))\s*\)\s*\]/;

  while (i < n) {
    const sk = skipRustNonCode(src, i);
    if (sk !== -1) {
      out += src.slice(i, sk);
      i = sk;
      continue;
    }
    if (src[i] === "#" && src[i + 1] === "[" && cfgTestRe.test(src.slice(i, i + 80))) {
      const m = src.slice(i, i + 80).match(cfgTestRe);
      const itemStart = skipAttrAndWs(src, i + m[0].length);
      const end = findCfgTestItemEnd(src, itemStart);
      if (src[end] === "\n" && (out.length === 0 || out.endsWith("\n"))) {
        i = end + 1;
      } else {
        i = end;
      }
      continue;
    }
    out += src[i++];
  }
  return out;
}

// Strips line and block comments from Rust/TS source while preserving string literals.
export function stripComments(src, { lineComments = true, blockComments = true, backticks = false, rust = false } = {}) {
  let out = "";
  let i = 0;
  const n = src.length;
  while (i < n) {
    const ch = src[i];
    const next = src[i + 1];
    if (lineComments && ch === "/" && next === "/") {
      while (i < n && src[i] !== "\n") i++;
      continue;
    }
    if (blockComments && ch === "/" && next === "*") {
      let depth = 1;
      i += 2;
      while (i < n && depth > 0) {
        if (rust && src[i] === "/" && src[i + 1] === "*") {
          depth++;
          i += 2;
          continue;
        }
        if (src[i] === "*" && src[i + 1] === "/") {
          depth--;
          i += 2;
          continue;
        }
        if (src[i] === "\n") out += "\n";
        i++;
      }
      continue;
    }
    if (rust && ch === "r" && (next === '"' || next === "#")) {
      let j = i + 1;
      while (j < n && src[j] === "#") j++;
      if (src[j] === '"') {
        const hashes = j - (i + 1);
        const endSeq = `"${"#".repeat(hashes)}`;
        const endIdx = src.indexOf(endSeq, j + 1);
        if (endIdx !== -1) {
          out += src.slice(i, endIdx + endSeq.length);
          i = endIdx + endSeq.length;
          continue;
        }
      }
    }
    if (rust && ch === "'") {
      // Only treat Rust char literals ('x' or '\n' / '\u{...}') as quoted, never lifetimes ('a, '_).
      if (next === "\\") {
        let j = i + 2;
        while (j < n && src[j] !== "'" && src[j] !== "\n" && j - i < 12) j++;
        if (src[j] === "'") {
          out += src.slice(i, j + 1);
          i = j + 1;
          continue;
        }
      } else if (next && next !== "\n" && src[i + 2] === "'") {
        out += src.slice(i, i + 3);
        i += 3;
        continue;
      }
      out += ch;
      i++;
      continue;
    }
    if (ch === '"' || (!rust && ch === "'") || (backticks && ch === "`")) {
      const quote = ch;
      out += ch;
      i++;
      while (i < n) {
        const c = src[i];
        out += c;
        if (c === "\\" && i + 1 < n) {
          out += src[i + 1];
          i += 2;
          continue;
        }
        i++;
        if (c === quote) break;
      }
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

export function checkMapRatchet(failures, notes, label, currentMap, limitMap, floorThreshold) {
  for (const [file, now] of Object.entries(currentMap)) {
    const limit = limitMap[file];
    if (limit === undefined) {
      failures.push(`${label}: new file '${file}' (${now}) exceeds threshold ${floorThreshold}`);
    } else if (now > limit) {
      failures.push(`${label}: '${file}' grew from ${limit} to ${now} (down-only ratchet)`);
    } else if (now < limit) {
      notes.push(`${label}: '${file}' improved ${limit} -> ${now}`);
    }
  }
  for (const [file, limit] of Object.entries(limitMap)) {
    if (!(file in currentMap)) {
      notes.push(`${label}: '${file}' dropped below ${floorThreshold} (was ${limit}, can remove from ratchet)`);
    }
  }
}

export function checkScalarRatchet(failures, notes, label, now, limit) {
  if (now > limit) {
    failures.push(`${label}: ${now} exceeds ratchet limit ${limit}`);
  } else if (now < limit) {
    notes.push(`${label}: improved ${limit} -> ${now}`);
  }
}

export function snakeToCamel(name) {
  return name.replace(/^_+/, "").replace(/_([a-z0-9])/g, (_, ch) => ch.toUpperCase());
}

export function splitTopLevel(src, sep = ",", { trackAngles = false, rust = false } = {}) {
  const parts = [];
  let start = 0;
  let parens = 0;
  let braces = 0;
  let brackets = 0;
  let angles = 0;
  let i = 0;
  while (i < src.length) {
    const ch = src[i];
    if (ch === '"' || (!rust && (ch === "'" || ch === "`"))) {
      const q = ch;
      i++;
      while (i < src.length) {
        if (src[i] === "\\" && i + 1 < src.length) {
          i += 2;
          continue;
        }
        if (src[i] === q) {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === "(") parens++;
    else if (ch === ")") parens = Math.max(0, parens - 1);
    else if (ch === "{") braces++;
    else if (ch === "}") braces = Math.max(0, braces - 1);
    else if (ch === "[") brackets++;
    else if (ch === "]") brackets = Math.max(0, brackets - 1);
    else if (trackAngles && ch === "<") angles++;
    else if (trackAngles && ch === ">" && src[i - 1] !== "=") angles = Math.max(0, angles - 1);
    else if (ch === sep && parens === 0 && braces === 0 && brackets === 0 && angles === 0) {
      parts.push(src.slice(start, i));
      start = i + 1;
    }
    i++;
  }
  parts.push(src.slice(start));
  return parts;
}

export function findMatchingDelim(src, openIdx, openCh, closeCh, { rust = false, ignoreArrowGt = false } = {}) {
  let depth = 0;
  let i = openIdx;
  while (i < src.length) {
    const ch = src[i];
    if (ch === '"' || (!rust && (ch === "'" || ch === "`"))) {
      const q = ch;
      i++;
      while (i < src.length) {
        if (src[i] === "\\" && i + 1 < src.length) {
          i += 2;
          continue;
        }
        if (src[i] === q) {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === openCh) depth++;
    else if (ch === closeCh && !(ignoreArrowGt && src[i - 1] === "=")) {
      depth--;
      if (depth === 0) return i;
    }
    i++;
  }
  return -1;
}
