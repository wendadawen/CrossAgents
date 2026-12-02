import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  checkMapRatchet,
  isRustTestFile,
  rustProdCode,
  stripComments,
  walkFiles,
} from "./common.mjs";

export function checkRustPhysicalTotalLoc(root, ratchet) {
  const failures = [];
  const notes = [];
  const maxTotal = ratchet.axis2.rustTotalMaxLoc;
  if (typeof maxTotal !== "number" || maxTotal > 1000) {
    failures.push(`Threshold ceiling violated: axis2.rustTotalMaxLoc=${maxTotal} must be <= 1000`);
  }
  const over = {};
  const allRs = [
    ...walkFiles(root, "crates", (p) => p.endsWith(".rs")),
    ...walkFiles(root, "apps/gui/src-tauri/src", (p) => p.endsWith(".rs")),
    ...walkFiles(root, "apps/android/src-tauri/src", (p) => p.endsWith(".rs")),
    ...walkFiles(root, "apps/android/wasm/src", (p) => p.endsWith(".rs")),
  ];
  for (const f of allRs) {
    const loc = readFileSync(resolve(root, f), "utf8").split("\n").length;
    if (loc > maxTotal) over[f] = loc;
  }
  checkMapRatchet(failures, notes, `Rust total LOC > ${maxTotal}`, over, ratchet.axis2.rustTotalOversizedFiles || {}, maxTotal);
  return { ok: failures.length === 0, failures, notes, over, maxTotal };
}

export function checkAxis2(root, ratchet, guiGraph) {
  const failures = [];
  const notes = [];

  // Hard anti-inflation ceilings: thresholds in scripts/arch-ratchet.json may only stay <= ceiling.
  if (ratchet.axis1.tsMaxFanOut > 12) failures.push(`Threshold ceiling violated: axis1.tsMaxFanOut=${ratchet.axis1.tsMaxFanOut} > 12`);
  if (ratchet.axis2.rustMaxLoc > 650) failures.push(`Threshold ceiling violated: axis2.rustMaxLoc=${ratchet.axis2.rustMaxLoc} > 650`);
  if (ratchet.axis2.tsMaxLoc > 500) failures.push(`Threshold ceiling violated: axis2.tsMaxLoc=${ratchet.axis2.tsMaxLoc} > 500`);
  if (ratchet.axis2.tsMaxExports > 12) failures.push(`Threshold ceiling violated: axis2.tsMaxExports=${ratchet.axis2.tsMaxExports} > 12`);
  if (ratchet.axis2.webTotalMaxLoc > 1000) failures.push(`Threshold ceiling violated: axis2.webTotalMaxLoc=${ratchet.axis2.webTotalMaxLoc} > 1000`);

  // 2a. Rust non-test file size budget (> 650 LOC) across ALL Rust crates (zero blind spots)
  const rustMax = ratchet.axis2.rustMaxLoc;
  const rustOver = {};
  const rsFiles = [
    ...walkFiles(root, "crates", (p) => /\/src\//.test(p) && p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "apps/gui/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "apps/android/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "apps/android/wasm/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
  ];
  for (const f of rsFiles) {
    const prod = rustProdCode(readFileSync(resolve(root, f), "utf8"));
    const loc = prod.split("\n").length;
    if (loc > rustMax) rustOver[f] = loc;
  }
  checkMapRatchet(failures, notes, `Rust LOC > ${rustMax}`, rustOver, ratchet.axis2.rustOversizedFiles, rustMax);

  // 2a-total. Physical total LOC budget (> 1000 lines, including inline #[cfg(test)] and test files)
  const rustTotal = checkRustPhysicalTotalLoc(root, ratchet);
  failures.push(...rustTotal.failures);
  notes.push(...rustTotal.notes);

  // 2b. TS/TSX non-test file size budget (> 500 LOC)
  const tsMax = ratchet.axis2.tsMaxLoc;
  const tsOver = {};
  const prodFiles = guiGraph.allTsFiles.filter((f) => !/\.test\.tsx?$/.test(f));
  for (const f of prodFiles) {
    const loc = readFileSync(resolve(root, f), "utf8").split("\n").length;
    if (loc > tsMax) tsOver[f] = loc;
  }
  checkMapRatchet(failures, notes, `TS LOC > ${tsMax}`, tsOver, ratchet.axis2.tsOversizedFiles, tsMax);

  // 2b-total. Physical total LOC budget (> 1000 lines) across ALL JS/TS/CSS source & scripts
  const webTotalMax = ratchet.axis2.webTotalMaxLoc;
  const webTotalOver = {};
  const webFiles = ["apps", "packages", "scripts"].flatMap((dir) =>
    walkFiles(
      root,
      dir,
      (p) =>
        /\.(ts|tsx|js|mjs|css)$/.test(p) &&
        !/(?:^|\/)(?:dist|pkg|gen|bindings|target|node_modules)\//.test(p),
    ),
  );
  for (const f of webFiles) {
    const loc = readFileSync(resolve(root, f), "utf8").split("\n").length;
    if (loc > webTotalMax) webTotalOver[f] = loc;
  }
  checkMapRatchet(failures, notes, `Web/Script total LOC > ${webTotalMax}`, webTotalOver, ratchet.axis2.webTotalOversizedFiles || {}, webTotalMax);

  // 2c. Export surface budget (> 12 exports)
  const maxExports = ratchet.axis2.tsMaxExports;
  const exportsOver = {};
  for (const f of prodFiles) {
    const src = stripComments(readFileSync(resolve(root, f), "utf8"), { backticks: true });
    const declMatches = src.match(/^\s*export\s+(?:default\s+)?(?:async\s+)?(?:function|const|let|var|class|type|interface|enum)\b/gm) || [];
    const reExportMatches = src.match(/^\s*export\s*\{([^}]+)\}/gm) || [];
    let count = declMatches.length;
    for (const block of reExportMatches) {
      const inner = block.replace(/^[^\{]*\{|\}[^}]*$/g, "");
      count += inner.split(",").map((s) => s.trim()).filter(Boolean).length;
    }
    if (count > maxExports) exportsOver[f] = count;
  }
  checkMapRatchet(failures, notes, `TS exports > ${maxExports}`, exportsOver, ratchet.axis2.tsExportsOver12, maxExports);

  return {
    failures,
    notes,
    summary: `rust>${rustMax}=${Object.keys(rustOver).length}, rustTotal>${rustTotal.maxTotal}=${Object.keys(rustTotal.over).length}, ts>${tsMax}=${Object.keys(tsOver).length}, webTotal>${webTotalMax}=${Object.keys(webTotalOver).length}, exports>${maxExports}=${Object.keys(exportsOver).length}`,
  };
}
