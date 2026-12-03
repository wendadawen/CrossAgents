import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  checkScalarRatchet,
  findMatchingDelim,
  isRustTestFile,
  rustProdCode,
  splitTopLevel,
  stripComments,
  walkFiles,
} from "./common.mjs";

/**
 * Axis 4d: Ensures every React 19 `useSyncExternalStore(...)` passes a stable subscribe
 * reference (never an inline arrow function or `function` literal as its 1st argument).
 */
export function checkUseSyncExternalStoreStability(src, file = "<input>") {
  const clean = stripComments(src, { backticks: true });
  const violations = [];
  const re = /\buseSyncExternalStore\b/g;
  let m;
  while ((m = re.exec(clean)) !== null) {
    let pos = m.index + m[0].length;
    while (pos < clean.length && /\s/.test(clean[pos])) pos++;
    if (clean[pos] === "<") {
      const endGeneric = findMatchingDelim(clean, pos, "<", ">", { ignoreArrowGt: true });
      if (endGeneric === -1) continue;
      pos = endGeneric + 1;
      while (pos < clean.length && /\s/.test(clean[pos])) pos++;
    }
    if (clean[pos] !== "(") continue;
    const closeParen = findMatchingDelim(clean, pos, "(", ")");
    if (closeParen === -1) continue;
    const args = splitTopLevel(clean.slice(pos + 1, closeParen), ",");
    const firstArg = (args[0] ?? "").trim();
    if (!firstArg) continue;

    let unstable = /^(?:async\s+)?function\b/.test(firstArg);
    if (!unstable) {
      // Detect any top-level arrow `=>` (depth 0 outside (), [], {}, strings) in arg 1.
      let p = 0;
      let b = 0;
      let k = 0;
      for (let i = 0; i < firstArg.length - 1; i++) {
        const ch = firstArg[i];
        if (ch === '"' || ch === "'" || ch === "`") {
          const q = ch;
          i++;
          while (i < firstArg.length) {
            if (firstArg[i] === "\\" && i + 1 < firstArg.length) {
              i += 2;
              continue;
            }
            if (firstArg[i] === q) break;
            i++;
          }
          continue;
        }
        if (ch === "(") p++;
        else if (ch === ")") p = Math.max(0, p - 1);
        else if (ch === "{") b++;
        else if (ch === "}") b = Math.max(0, b - 1);
        else if (ch === "[") k++;
        else if (ch === "]") k = Math.max(0, k - 1);
        else if (ch === "=" && firstArg[i + 1] === ">" && p === 0 && b === 0 && k === 0) {
          unstable = true;
          break;
        }
      }
    }
    if (unstable) {
      const line = clean.slice(0, m.index).split("\n").length;
      violations.push(`React 19 useSyncExternalStore unstable inline subscribe in ${file}:${line}`);
    }
  }
  return violations;
}

function countEventCallbackResets(src) {
  const triggerRe = /\b(?:onHubEvent|onEvent|addEventListener|subscribe)\s*\(/g;
  let resetCount = 0;
  let resetAllCount = 0;
  let m;
  while ((m = triggerRe.exec(src)) !== null) {
    let i = m.index + m[0].length;
    let depth = 1;
    const start = i;
    while (i < src.length && depth > 0) {
      const ch = src[i];
      if (ch === "(") depth++;
      else if (ch === ")") depth--;
      i++;
    }
    const callBody = src.slice(start, i);
    resetAllCount += (callBody.match(/\.resetAll\s*\(/g) || []).length;
    resetCount += (callBody.match(/\.reset\s*\(/g) || []).length;
  }
  return { resetCount, resetAllCount };
}

const ALL_RUST_PROD_DIRS = [
  "crates/core/src",
  "crates/api-types/src",
  "crates/store-sqlite/src",
  "crates/link/src",
  "crates/plugins/src",
  "crates/hub/src",
  "crates/orchestrator/src",
  "crates/drivers/src",
  "crates/cli/src",
  "crates/mock-agent/src",
  "apps/desktop/src-tauri/src",
  "apps/mobile/src-tauri/src",
  "crates/link-wasm/src",
];

function countRustProdMatches(root, crateDir, re) {
  const files = walkFiles(root, crateDir, (p) => p.endsWith(".rs") && !isRustTestFile(p));
  let count = 0;
  for (const f of files) {
    const prod = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
    count += (prod.match(re) || []).length;
  }
  return count;
}

export function checkRustProdUnwraps(root, ratchet) {
  const failures = [];
  const notes = [];
  const unwrapSummary = {};
  const configured = ratchet.axis4?.rustProdUnwraps ?? {};
  for (const [crateDir, limit] of Object.entries(configured)) {
    const count = countRustProdMatches(root, crateDir, /\.unwrap\(\)/g);
    unwrapSummary[crateDir] = count;
    checkScalarRatchet(failures, notes, `Production .unwrap() in ${crateDir}`, count, limit ?? 0);
  }
  for (const extraDir of ["crates/cli/src", "crates/mock-agent/src"]) {
    if (!(extraDir in configured)) {
      unwrapSummary[extraDir] = countRustProdMatches(root, extraDir, /\.unwrap\(\)/g);
    }
  }
  return { failures, notes, unwrapSummary };
}

export function checkRustProdExpects(root, ratchet = {}) {
  const failures = [];
  const notes = [];
  const expectSummary = {};
  const configured = ratchet.axis4?.rustProdExpects;
  const dirs = new Set([...ALL_RUST_PROD_DIRS, ...Object.keys(configured ?? {})]);
  for (const crateDir of dirs) {
    const count = countRustProdMatches(root, crateDir, /\.expect\s*\(/g);
    expectSummary[crateDir] = count;
    if (configured && crateDir in configured) {
      checkScalarRatchet(failures, notes, `Production .expect() in ${crateDir}`, count, configured[crateDir] ?? 0);
    }
  }
  return { ok: failures.length === 0, failures, notes, expectSummary };
}

export function checkAxis4(root, ratchet, guiGraph) {
  const failures = [];
  const notes = [];

  // 4a. No naked reqwest::Client::new() in hub/drivers/plugins
  const reqwestSummary = {};
  for (const crateDir of ["crates/hub/src", "crates/drivers/src", "crates/plugins/src"]) {
    const count = countRustProdMatches(root, crateDir, /reqwest::Client::new\s*\(/g);
    reqwestSummary[crateDir] = count;
    if (crateDir in (ratchet.axis4.nakedReqwestClientNew ?? {})) {
      checkScalarRatchet(
        failures,
        notes,
        `Naked reqwest::Client::new() in ${crateDir}`,
        count,
        ratchet.axis4.nakedReqwestClientNew[crateDir] ?? 0,
      );
    }
  }

  // 4b. Production .unwrap() & .expect() ratchets (supports crates/* and apps/* paths in arch-ratchet.json)
  const unwraps = checkRustProdUnwraps(root, ratchet);
  failures.push(...unwraps.failures);
  notes.push(...unwraps.notes);
  const unwrapSummary = unwraps.unwrapSummary;

  const expects = checkRustProdExpects(root, ratchet);
  failures.push(...expects.failures);
  notes.push(...expects.notes);
  const expectTotal = Object.values(expects.expectSummary).reduce((a, b) => a + b, 0);

  // 4c. No reset() / resetAll() inside event callbacks
  const prodFiles = guiGraph.allTsFiles.filter((f) => !/\.test\.tsx?$/.test(f));
  let totalEventReset = 0;
  let totalEventResetAll = 0;
  for (const f of prodFiles) {
    const clean = stripComments(readFileSync(resolve(root, f), "utf8"), { backticks: true });
    const { resetCount, resetAllCount } = countEventCallbackResets(clean);
    totalEventReset += resetCount;
    totalEventResetAll += resetAllCount;
  }
  checkScalarRatchet(
    failures,
    notes,
    "GUI event callback .reset()",
    totalEventReset,
    ratchet.axis4.guiEventCallbackReset,
  );
  checkScalarRatchet(
    failures,
    notes,
    "GUI event callback .resetAll()",
    totalEventResetAll,
    ratchet.axis4.guiEventCallbackResetAll,
  );

  // 4d. React 19 useSyncExternalStore Stable Subscribe Guard
  let unstableSyncStores = 0;
  for (const f of prodFiles) {
    const src = readFileSync(resolve(root, f), "utf8");
    if (!src.includes("useSyncExternalStore")) continue;
    const hits = checkUseSyncExternalStoreStability(src, f);
    unstableSyncStores += hits.length;
    failures.push(...hits);
  }

  // 4e. No window.innerHeight in ui/floating.ts placeFloating
  const floatingSrc = stripComments(readFileSync(resolve(root, "apps/gui/src/ui/floating.ts"), "utf8"), { backticks: true });
  const placeMatch = floatingSrc.match(/export function placeFloating[\s\S]*?\n\}/);
  if (!placeMatch) {
    failures.push("floating.ts: cannot locate export function placeFloating");
  } else if (/\bwindow\.innerHeight\b/.test(placeMatch[0])) {
    failures.push("floating.ts: placeFloating must never read window.innerHeight directly");
  }
  const innerHeightHits = (floatingSrc.match(/\bwindow\.innerHeight\b/g) || []).length;
  checkScalarRatchet(
    failures,
    notes,
    "floating.ts window.innerHeight fallback",
    innerHeightHits,
    ratchet.axis4.floatingWindowInnerHeight,
  );

  // 4f. Workspace Rust Clippy Lints in Cargo.toml
  const cargoToml = readFileSync(resolve(root, "Cargo.toml"), "utf8");
  for (const lint of ["await_holding_lock", "dbg_macro", "todo", "unimplemented"]) {
    const re = new RegExp(`^\\s*${lint}\\s*=\\s*"deny"`, "m");
    if (!re.test(cargoToml)) {
      failures.push(`Cargo.toml [workspace.lints.clippy] missing ${lint} = "deny"`);
    }
  }

  return {
    failures,
    notes,
    summary: `reqwestNew=${JSON.stringify(reqwestSummary)}, unwraps=${JSON.stringify(unwrapSummary)}, expectsTotal=${expectTotal}, eventReset=${totalEventReset}, unstableSyncStores=${unstableSyncStores}`,
  };
}
