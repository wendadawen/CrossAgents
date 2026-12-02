// UI metrics: the numbers the ratchet in ui-metrics.json holds down. Node built-ins only.
//
//   node scripts/ui-metrics.mjs          print the table
//   node scripts/ui-metrics.mjs --json   print JSON
//
// `measure()` and `checkBreakpoints()` are what scripts/ui-metrics.test.mjs (the guard) calls.
import { readdirSync, readFileSync, existsSync } from "node:fs";
import { join, relative, sep, basename } from "node:path";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
export const DEFAULT_SRC = join(here, "../src");
export const NEW_DIRS = ["app", "features", "ui", "styles", "platform"];
/** Modules the page code reaches the hub through. */
const DATA_LAYER = ["api", "hub", "session", "workspace", "outbox"];
/** Files that may mention platform primitives (outside platform/, main.tsx, remote/). */
const PLATFORM_OK_FILES = new Set(["api.ts", "hub.ts", "session.ts", "workspace.ts", "outbox.ts", "tauriBridge.ts", "bridge.d.ts", "env.d.ts", "main.tsx"]);

function walk(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) walk(full, out);
    else if (/\.(css|ts|tsx)$/.test(entry.name)) out.push(full);
  }
  return out;
}

function stripCssComments(text) {
  return text.replace(/\/\*[\s\S]*?\*\//g, "");
}
function stripTsComments(text) {
  return text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:"'`\\])\/\/.*$/gm, "$1");
}
const count = (text, re) => (text.match(re) || []).length;

const COLOR_RE = /#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|oklch|color-mix)\(/g;
const FONT_SIZE_RE = /font-size\s*:\s*[\d.]+px/g;
const SPACING_DECL_RE = /(?<![\w-])(?:padding|margin|gap|row-gap|column-gap)(?:-[a-z]+)*\s*:\s*([^;}]*)/g;
const PLATFORM_RE = /\bmatchMedia\(|\b__TARGET__\b|\bgetBridge\(\)|\bremoteClient\b|\buseIsNarrow\(|\buseIsTouch\(|\bisCoarsePointer\(/g;
const API_CALL_RE = /\bapi\.[A-Za-z_$][\w$]*\(/g;
const INLINE_STYLE_RE = /style=\{\{/g;
// A px number that is not a hairline: anything but 0 and 1.
const NON_HAIRLINE_PX_RE = /(?<![\d.])(?:[2-9]|\d{2,}|\d+\.\d+)(?:\.\d+)?px/;

function spacingDecls(css) {
  let n = 0;
  for (const m of css.matchAll(SPACING_DECL_RE)) {
    if (NON_HAIRLINE_PX_RE.test(m[1].replace(/0?\.\d+px/g, "9px"))) n++;
  }
  return n;
}

/** `@media` / `@container` preludes that mention a width, as {kind, prelude}. */
function widthRules(css) {
  const out = [];
  for (const m of css.matchAll(/@(media|container)\b([^{]*)\{/g)) {
    if (/width/.test(m[2])) out.push({ kind: m[1], prelude: m[2] });
  }
  return out;
}
function widthNumbers(rules) {
  const out = [];
  for (const r of rules) for (const m of r.prelude.matchAll(/(\d+(?:\.\d+)?)px/g)) out.push(Number(m[1]));
  return out;
}

function selectorsOf(css) {
  const out = new Set();
  for (const m of css.matchAll(/([^{};]+)\{/g)) {
    const prelude = m[1].trim();
    if (!prelude || prelude.startsWith("@")) continue;
    if (/^(from|to|\d+(\.\d+)?%)(\s*,\s*(from|to|\d+(\.\d+)?%))*$/.test(prelude)) continue;
    for (const sel of prelude.split(",")) {
      const s = sel.trim().replace(/\s+/g, " ");
      if (s) out.add(s);
    }
  }
  return out;
}

function importsDataLayer(src) {
  const re = /(?:from\s+|import\s*\(\s*|import\s+)["']([^"']+)["']/g;
  for (const m of src.matchAll(re)) {
    const spec = m[1].replace(/\.(ts|tsx)$/, "");
    if (!spec.startsWith(".")) continue;
    const last = spec.split("/").pop();
    if (DATA_LAYER.includes(last)) {
      // `./api` from src root or `../api` from a subdirectory: the data layer, not e.g. `lib/api`.
      const segs = spec.split("/");
      if (segs.length === 2 || segs.every((s, i) => s === ".." || i === segs.length - 1)) return true;
    }
  }
  return false;
}

function isPageFile(name) {
  return /(Page|Route)\.tsx$/.test(name);
}

function classify(src, file) {
  const rel = relative(src, file).split(sep).join("/");
  const area = rel.includes("/") ? rel.split("/")[0] : "";
  return { rel, area, name: basename(file) };
}

function emptyCounts() {
  return {
    hardColorsCss: 0,
    hardColorsTsx: 0,
    fontSizePx: 0,
    spacingPx: 0,
    widthMedia: 0,
    dataImportComponents: 0,
    apiCallsOutsidePages: 0,
    platformChecks: 0,
    inlineStyles: 0,
  };
}

export function measure(src = DEFAULT_SRC) {
  const files = walk(src).map((file) => ({ file, ...classify(src, file), text: readFileSync(file, "utf8") }));
  const css = files.filter((f) => f.name.endsWith(".css"));
  const code = files.filter((f) => /\.tsx?$/.test(f.name) && !/\.test\.tsx?$/.test(f.name));
  const isModule = (f) => f.name.endsWith(".module.css");
  const isTokens = (f) => f.name === "tokens.css";
  const legacyCss = css.filter((f) => !(f.area === "styles" || isModule(f) || f.name === "fonts.css" || f.area === "dev"));

  const legacy = {
    legacyCssLines: legacyCss.reduce((n, f) => n + f.text.split("\n").length - (f.text.endsWith("\n") ? 1 : 0), 0),
    overlayLines: css
      .filter((f) => f.rel === "phone.css" || f.rel === "mobile.css")
      .reduce((n, f) => n + f.text.split("\n").length - (f.text.endsWith("\n") ? 1 : 0), 0),
  };

  // Per-scope counts. `scope(f)` picks the files to include.
  const countScope = (scope, { platformExempt }) => {
    const c = emptyCounts();
    for (const f of css.filter(scope)) {
      if (isTokens(f)) continue;
      const t = stripCssComments(f.text);
      c.hardColorsCss += count(t, COLOR_RE);
      c.fontSizePx += count(t, FONT_SIZE_RE);
      c.spacingPx += spacingDecls(t);
      c.widthMedia += widthRules(t).filter((r) => r.kind === "media").length;
    }
    for (const f of code.filter(scope)) {
      const t = stripTsComments(f.text);
      if (f.name.endsWith(".tsx")) {
        c.hardColorsTsx += count(t, /#[0-9a-fA-F]{3,8}\b(?=["'`;\s)])|\b(?:rgba?|hsla?|oklch)\(/g);
        c.inlineStyles += count(t, INLINE_STYLE_RE);
        if (!isPageFile(f.name)) c.apiCallsOutsidePages += count(t, API_CALL_RE);
        if (!isPageFile(f.name) && importsDataLayer(t)) c.dataImportComponents++;
      }
      if (!platformExempt(f)) c.platformChecks += count(t, PLATFORM_RE);
    }
    return c;
  };

  const oldScope = (f) => !NEW_DIRS.includes(f.area);
  const platformExemptOld = (f) =>
    f.area === "remote" || f.rel === "main.tsx" || (!f.rel.includes("/") && PLATFORM_OK_FILES.has(f.name));
  const oldCounts = countScope(oldScope, { platformExempt: platformExemptOld });
  // Old "data" count is across the old directories; dev/ and remote/ are not page components.
  const oldComponents = code.filter((f) => oldScope(f) && f.name.endsWith(".tsx") && !isPageFile(f.name) && f.area !== "dev" && f.area !== "remote" && importsDataLayer(stripTsComments(f.text))).length;
  oldCounts.dataImportComponents = oldComponents;

  // Widths and duplicates are project-wide.
  const allWidthRules = css.flatMap((f) => widthRules(stripCssComments(f.text)).map((r) => ({ ...r, file: f })));
  const norm = (n) => (n === 719 ? 720 : n === 1179 ? 1180 : n);
  const distinct = new Set(widthNumbers(allWidthRules).map(norm));
  const mediaWidth = allWidthRules.filter((r) => r.kind === "media").length;
  // 1180 / 1179 inside a width condition outside frame.css (tokens.css's --bp-* are checked by checkBreakpoints).
  const outside1180 = allWidthRules.filter((r) => r.file.name !== "frame.css" && !isTokens(r.file)).reduce(
    (n, r) => n + widthNumbers([r]).filter((v) => v === 1179 || v === 1180).length,
    0,
  );

  const styleFiles = [...legacyCss, ...css.filter((f) => f.area === "styles")];
  const owners = new Map();
  for (const f of styleFiles) for (const sel of selectorsOf(stripCssComments(f.text))) owners.set(sel, (owners.get(sel) || 0) + 1);
  const duplicateSelectors = [...owners.values()].filter((n) => n >= 2).length;
  const globalStylesSelectors = styleFiles.reduce((n, f) => n + selectorsOf(stripCssComments(f.text)).size, 0);
  const moduleGlobalSelectors = css.filter(isModule).reduce((n, f) => n + count(stripCssComments(f.text), /:global\(/g), 0);
  const globalCssSelectors = globalStylesSelectors + moduleGlobalSelectors;

  const total = {
    legacyCssLines: legacy.legacyCssLines,
    overlayLines: legacy.overlayLines,
    hardColorsCss: oldCounts.hardColorsCss,
    hardColorsTsx: oldCounts.hardColorsTsx,
    fontSizePx: oldCounts.fontSizePx,
    spacingPx: oldCounts.spacingPx,
    widthMediaRules: mediaWidth,
    widthDistinctValues: distinct.size,
    width1180OutsideFrame: outside1180,
    duplicateSelectors,
    dataImportComponents: oldCounts.dataImportComponents,
    apiCallsOutsidePages: oldCounts.apiCallsOutsidePages,
    platformChecks: oldCounts.platformChecks,
    inlineStyles: oldCounts.inlineStyles,
  };

  const newDirs = {};
  for (const dir of NEW_DIRS) {
    const c = countScope((f) => f.area === dir, { platformExempt: (f) => f.area === "platform" });
    newDirs[dir] = {
      hardColors: c.hardColorsCss + c.hardColorsTsx,
      fontSizePx: c.fontSizePx,
      spacingPx: c.spacingPx,
      widthMedia: c.widthMedia,
      dataImportComponents: c.dataImportComponents,
      apiCallsOutsidePages: c.apiCallsOutsidePages,
      platformChecks: c.platformChecks,
      inlineStyles: c.inlineStyles,
    };
  }
  return { total, newDirs, globalCssSelectors };
}

/** Problems with the 720 / 1180 breakpoint rules. Missing tokens.css / frame.css are skipped. */
export function checkBreakpoints(src = DEFAULT_SRC) {
  const problems = [];
  const files = walk(src).filter((f) => f.endsWith(".css")).map((file) => ({ file, ...classify(src, file), text: stripCssComments(readFileSync(file, "utf8")) }));

  const bpFile = join(src, "platform/breakpoints.ts");
  const tokens = files.find((f) => f.rel === "styles/tokens.css");
  if (tokens && existsSync(bpFile)) {
    const ts = readFileSync(bpFile, "utf8");
    const narrow = Number(ts.match(/BP_NARROW\s*=\s*(\d+)/)?.[1]);
    const overlay = Number(ts.match(/BP_OVERLAY_PANEL\s*=\s*(\d+)/)?.[1]);
    const cssNarrow = Number(tokens.text.match(/--bp-narrow\s*:\s*(\d+)px/)?.[1]);
    const cssOverlay = Number(tokens.text.match(/--bp-overlay-panel\s*:\s*(\d+)px/)?.[1]);
    if (narrow !== cssNarrow) problems.push(`breakpoints.ts BP_NARROW=${narrow} but tokens.css --bp-narrow=${cssNarrow}`);
    if (overlay !== cssOverlay) problems.push(`breakpoints.ts BP_OVERLAY_PANEL=${overlay} but tokens.css --bp-overlay-panel=${cssOverlay}`);
  }

  const frame = files.find((f) => f.rel === "styles/frame.css");
  if (frame) {
    for (const n of widthNumbers(widthRules(frame.text))) {
      if (![719, 720, 1179, 1180].includes(n)) problems.push(`styles/frame.css uses width ${n}px; only 719/720/1179/1180 are allowed`);
    }
  }

  const newCss = files.filter((f) => NEW_DIRS.includes(f.area) && f.rel !== "styles/frame.css" && f.rel !== "styles/tokens.css" && f.name !== "fonts.css");
  for (const f of newCss) {
    for (const n of widthNumbers(widthRules(f.text))) {
      if (![719, 720].includes(n)) problems.push(`${f.rel} uses width ${n}px; components only use 719/720`);
    }
  }
  for (const f of files.filter((f) => NEW_DIRS.includes(f.area))) {
    for (const r of widthRules(f.text)) {
      if (r.kind === "media") problems.push(`${f.rel} has a viewport width @media (${r.prelude.trim()}); use @container app`);
    }
  }
  return problems;
}

const LABELS = {
  legacyCssLines: "旧 CSS 行数",
  overlayLines: "覆盖层行数 (phone+mobile)",
  hardColorsCss: "写死颜色 (CSS)",
  hardColorsTsx: "写死颜色 (tsx)",
  fontSizePx: "写死字号",
  spacingPx: "写死间距",
  widthMediaRules: "视口宽度 @media",
  widthDistinctValues: "不同宽度值个数",
  width1180OutsideFrame: "1180 在 frame.css 以外",
  duplicateSelectors: "重复选择器",
  dataImportComponents: "组件直接取数据 (旧目录)",
  apiCallsOutsidePages: "组件直接调接口",
  platformChecks: "散落的平台判断",
  inlineStyles: "内联样式",
};

function main() {
  const result = measure();
  const problems = checkBreakpoints();
  if (process.argv.includes("--json")) {
    console.log(JSON.stringify({ ...result, breakpointProblems: problems }, null, 2));
    return;
  }
  for (const [key, label] of Object.entries(LABELS)) console.log(`${label.padEnd(30)} ${result.total[key]}`);
  console.log(`${"全局 CSS 选择器（报告）".padEnd(30)} ${result.globalCssSelectors}`);
  console.log("\n新目录（必须全是 0）");
  for (const [dir, c] of Object.entries(result.newDirs)) {
    const nonzero = Object.entries(c).filter(([, v]) => v);
    console.log(`  ${dir.padEnd(10)} ${nonzero.length ? nonzero.map(([k, v]) => `${k}=${v}`).join(" ") : "0"}`);
  }
  console.log(problems.length ? `\n断点问题:\n  ${problems.join("\n  ")}` : "\n断点一致性 OK");
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) main();
