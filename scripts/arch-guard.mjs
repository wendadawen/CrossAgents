#!/usr/bin/env node
/**
 * CrossAgents 8-Axis Industrial CI Anti-Rot Guard Engine.
 * Zero external dependencies (pure Node 22+ built-ins).
 *
 * Usage:
 *   node scripts/arch-guard.mjs [--require-cargo] [--json]
 */

import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { checkAxis1 } from "./arch-guard/axis1-boundaries.mjs";
import { checkAxis2, checkRustPhysicalTotalLoc } from "./arch-guard/axis2-budgets.mjs";
import { checkTauriIpcContracts } from "./arch-guard/axis3-ipc.mjs";
import {
  checkApiRouteParity,
  checkApiVersionParity,
  checkAxis3,
  checkDuplicateRustImports,
  checkLegacyCompat,
} from "./arch-guard/axis3-parity.mjs";
import { checkAxis4, checkRustProdUnwraps, checkUseSyncExternalStoreStability } from "./arch-guard/axis4-runtime.mjs";
import {
  checkAxis5,
  checkAxis6,
  checkAxis7,
  checkAxis8,
  checkLegacyTerminology,
} from "./arch-guard/axis5-8-guards.mjs";
import { DEFAULT_ROOT, rustProdCode } from "./arch-guard/common.mjs";
import { buildGuiGraph } from "./arch-guard/graph.mjs";

export {
  checkApiRouteParity,
  checkApiVersionParity,
  checkAxis8,
  checkDuplicateRustImports,
  checkLegacyCompat,
  checkLegacyTerminology,
  checkRustPhysicalTotalLoc,
  checkRustProdUnwraps,
  checkTauriIpcContracts,
  checkUseSyncExternalStoreStability,
  rustProdCode,
};

export function runArchGuard({ root = DEFAULT_ROOT, requireCargo = false, quiet = false } = {}) {
  const t0 = performance.now();
  const ratchet = JSON.parse(readFileSync(resolve(root, "scripts/arch-ratchet.json"), "utf8"));
  const guiGraph = buildGuiGraph(root);

  const axes = [
    ["Axis 1 (Boundaries & Coupling)", () => checkAxis1(root, ratchet, guiGraph, requireCargo)],
    ["Axis 2 (Size & Export Budgets)", () => checkAxis2(root, ratchet, guiGraph)],
    ["Axis 3 (Parity, Types, IPC & Dead Code)", () => checkAxis3(root, ratchet, guiGraph)],
    ["Axis 4 (Runtime, Concurrency & React-19)", () => checkAxis4(root, ratchet, guiGraph)],
    ["Axis 5 (Data & Migration Safety)", () => checkAxis5(root, ratchet)],
    ["Axis 6 (Cross-Platform UI, CSP & Copy)", () => checkAxis6(root, guiGraph)],
    ["Axis 7 (Test Pyramid & Hygiene)", () => checkAxis7(root, ratchet)],
    ["Axis 8 (Baseline Test Pyramid & CI Wiring)", () => checkAxis8(root)],
  ];

  const allFailures = [];
  const results = [];
  for (const [name, fn] of axes) {
    const start = performance.now();
    const res = fn();
    const ms = Math.round(performance.now() - start);
    results.push({ name, ms, ...res });
    for (const f of res.failures) allFailures.push(`[${name}] ${f}`);
  }
  const totalMs = Math.round(performance.now() - t0);

  if (!quiet) {
    for (const r of results) {
      const status = r.failures.length === 0 ? "PASS" : "FAIL";
      console.log(`[${status}] ${r.name} (${r.ms}ms) — ${r.summary}`);
      for (const note of r.notes) console.log(`  note: ${note}`);
    }
    if (allFailures.length > 0) {
      console.error(`\nArch-Guard FAILED (${allFailures.length} violations, ${totalMs}ms):`);
      for (const f of allFailures) console.error(`  - ${f}`);
    } else {
      console.log(`\nArch-Guard: all 8 axes PASS in ${totalMs}ms.`);
    }
  }

  return { ok: allFailures.length === 0, totalMs, results, failures: allFailures };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const args = new Set(process.argv.slice(2));
  const res = runArchGuard({
    requireCargo: args.has("--require-cargo"),
    quiet: args.has("--json"),
  });
  if (args.has("--json")) {
    console.log(JSON.stringify(res, null, 2));
  }
  if (!res.ok) process.exit(1);
}
