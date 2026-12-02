#!/usr/bin/env node
/**
 * CrossAgents 8-Axis Industrial CI Anti-Rot Guard Engine.
 * Zero external dependencies (pure Node 22+ built-ins).
 *
 * Usage:
 *   node scripts/arch-guard.mjs [--require-cargo] [--json]
 */

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, posix, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const DEFAULT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/** Recursively walks `dir` returning repo-relative POSIX paths matching `pred`. */
function walkFiles(root, relDir, pred) {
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

function isRustTestFile(rel) {
  return (
    /\/tests\//.test(rel) ||
    /\/tests\.rs$/.test(rel) ||
    /\/tests_[^/]+\.rs$/.test(rel)
  );
}

/** Returns only production Rust code before the first `#[cfg(test)]` module/block. */
function rustProdCode(src) {
  const match = src.match(/^\s*#\[cfg\(test\)\]/m);
  return match ? src.slice(0, match.index) : src;
}

// Strips line and block comments from Rust/TS source while preserving string literals.
function stripComments(src, { lineComments = true, blockComments = true, backticks = false, rust = false } = {}) {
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

function resolveTsImport(fileSet, fromFile, spec) {
  if (!spec.startsWith(".")) return null;
  const base = posix.normalize(posix.join(posix.dirname(fromFile), spec));
  for (const candidate of [base, `${base}.ts`, `${base}.tsx`, `${base}/index.ts`, `${base}/index.tsx`]) {
    if (fileSet.has(candidate)) return candidate;
  }
  return null;
}

function extractImportSpecifiers(src) {
  const clean = stripComments(src, { backticks: true });
  const specs = [];
  const importRe = /(?:import|export)\s+(?:type\s+)?(?:[^"';]*?\s+from\s+)?["']([^"']+)["']|import\(\s*["']([^"']+)["']\s*\)/g;
  let m;
  while ((m = importRe.exec(clean)) !== null) {
    const spec = m[1] || m[2];
    if (spec) specs.push(spec);
  }
  return { clean, specs };
}

function parseTsImports(src, fileSet, fromFile) {
  const { specs } = extractImportSpecifiers(src);
  const deps = new Set();
  for (const spec of specs) {
    const target = resolveTsImport(fileSet, fromFile, spec);
    if (target && target !== fromFile) deps.add(target);
  }
  return deps;
}

function checkMultiPlatformBoundaries(root, failures) {
  const resolveSpec = (fromFile, spec) => (spec.startsWith(".") ? posix.normalize(posix.join(posix.dirname(fromFile), spec)) : spec);
  const isReact = (spec) => spec === "react" || spec.startsWith("react/") || spec === "react-dom" || spec.startsWith("react-dom/");
  const isTauri = (spec) => spec === "@tauri-apps" || spec.startsWith("@tauri-apps/");
  const isApps = (spec, resolved) => spec.startsWith("apps/") || resolved.startsWith("apps/");
  const isPkg = (pkg, spec, resolved) =>
    spec === `@crossagents/${pkg}` ||
    spec.startsWith(`@crossagents/${pkg}/`) ||
    resolved === `packages/${pkg}` ||
    resolved.startsWith(`packages/${pkg}/`);

  let violations = 0;
  const fail = (msg) => {
    violations++;
    failures.push(msg);
  };

  const pkgRules = [
    {
      dir: "packages/protocol/src",
      noDom: true,
      checkSpec: (f, spec, resolved) => {
        if (isReact(spec)) fail(`Layer boundary: ${f} must not import React ('${spec}')`);
        if (isTauri(spec)) fail(`Layer boundary: ${f} must not import Tauri ('${spec}')`);
        if (isApps(spec, resolved)) fail(`Layer boundary: ${f} must not import apps/* ('${spec}')`);
        if (isPkg("core", spec, resolved)) fail(`Layer boundary: ${f} must not import packages/core ('${spec}')`);
      },
    },
    {
      dir: "packages/core/src",
      noDom: true,
      checkSpec: (f, spec, resolved) => {
        if (isReact(spec)) fail(`Layer boundary: ${f} must not import React ('${spec}')`);
        if (isTauri(spec)) fail(`Layer boundary: ${f} must not import Tauri ('${spec}')`);
        if (isApps(spec, resolved)) fail(`Layer boundary: ${f} must not import apps/* ('${spec}')`);
      },
    },
  ];

  for (const rule of pkgRules) {
    for (const f of walkFiles(root, rule.dir, (p) => /\.tsx?$/.test(p))) {
      const { clean, specs } = extractImportSpecifiers(readFileSync(resolve(root, f), "utf8"));
      for (const spec of specs) {
        rule.checkSpec(f, spec, resolveSpec(f, spec));
      }
      if (rule.noDom && /\b(?:window|document)\./.test(clean)) {
        fail(`Layer boundary: ${f} must not reference DOM globals (window./document.)`);
      }
    }
  }

  const shells = ["desktop", "mobile", "web"];
  for (const self of shells) {
    for (const f of walkFiles(root, `apps/${self}`, (p) => /\.(?:ts|tsx|js|mjs)$/.test(p))) {
      const { specs } = extractImportSpecifiers(readFileSync(resolve(root, f), "utf8"));
      for (const spec of specs) {
        const resolved = resolveSpec(f, spec);
        for (const other of shells) {
          if (other === self) continue;
          if (spec.startsWith(`apps/${other}/`) || resolved.startsWith(`apps/${other}/`)) {
            fail(`Shell boundary: ${f} must not cross-import apps/${other} ('${spec}')`);
          }
        }
      }
    }
  }

  return violations;
}

function loadCrateGraph(root, requireCargo) {
  try {
    const raw = execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    });
    const meta = JSON.parse(raw);
    const wsIds = new Set(meta.workspace_members);
    const graph = new Map();
    for (const pkg of meta.packages) {
      if (!wsIds.has(pkg.id)) continue;
      const normal = new Set();
      const all = new Set();
      for (const dep of pkg.dependencies) {
        if (!dep.path) continue;
        all.add(dep.name);
        if (!dep.kind || dep.kind === "normal") normal.add(dep.name);
      }
      graph.set(pkg.name, { normal, all });
    }
    return { source: "cargo-metadata", graph };
  } catch (err) {
    if (requireCargo || err?.code !== "ENOENT") {
      throw new Error(`cargo metadata failed: ${err?.message ?? err}`);
    }
    // Fallback for JS-only CI runners without Rust toolchain installed.
    const graph = new Map();
    const tomls = walkFiles(root, "crates", (p) => /^crates\/[^/]+\/Cargo\.toml$/.test(p));
    for (const rel of tomls) {
      const txt = readFileSync(resolve(root, rel), "utf8");
      const nameMatch = txt.match(/^\s*name\s*=\s*"([^"]+)"/m);
      if (!nameMatch) continue;
      const normal = new Set();
      const all = new Set();
      let section = "";
      for (const line of txt.split("\n")) {
        const sec = line.match(/^\s*\[([^\]]+)\]/);
        if (sec) {
          section = sec[1];
          continue;
        }
        const dep = line.match(/^\s*(crossagents-[a-z0-9-]+)\s*=/);
        if (!dep) continue;
        if (section === "dependencies") {
          normal.add(dep[1]);
          all.add(dep[1]);
        } else if (section === "dev-dependencies" || section === "build-dependencies") {
          all.add(dep[1]);
        }
      }
      graph.set(nameMatch[1], { normal, all });
    }
    return { source: "cargo-toml-fallback", graph };
  }
}

function checkMapRatchet(failures, notes, label, currentMap, limitMap, floorThreshold) {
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

function checkScalarRatchet(failures, notes, label, now, limit) {
  if (now > limit) {
    failures.push(`${label}: ${now} exceeds ratchet limit ${limit}`);
  } else if (now < limit) {
    notes.push(`${label}: improved ${limit} -> ${now}`);
  }
}

function buildGuiGraph(root) {
  const allTsFiles = walkFiles(root, "apps/gui/src", (p) => /\.tsx?$/.test(p));
  const fileSet = new Set(allTsFiles);
  const adj = new Map();
  const rev = new Map();
  for (const f of allTsFiles) {
    adj.set(f, new Set());
    rev.set(f, new Set());
  }
  for (const f of allTsFiles) {
    const src = readFileSync(resolve(root, f), "utf8");
    const deps = parseTsImports(src, fileSet, f);
    for (const target of deps) {
      adj.get(f).add(target);
      rev.get(target).add(f);
    }
  }
  return { allTsFiles, adj, rev };
}

function tarjanScc(nodes, adj, prodSet) {
  let index = 0;
  const indices = new Map();
  const lowlink = new Map();
  const onStack = new Set();
  const stack = [];
  const sccs = [];

  const strongconnect = (v) => {
    indices.set(v, index);
    lowlink.set(v, index);
    index++;
    stack.push(v);
    onStack.add(v);
    for (const w of adj.get(v) || []) {
      if (!prodSet.has(w)) continue;
      if (!indices.has(w)) {
        strongconnect(w);
        lowlink.set(v, Math.min(lowlink.get(v), lowlink.get(w)));
      } else if (onStack.has(w)) {
        lowlink.set(v, Math.min(lowlink.get(v), indices.get(w)));
      }
    }
    if (lowlink.get(v) === indices.get(v)) {
      const comp = [];
      let w;
      do {
        w = stack.pop();
        onStack.delete(w);
        comp.push(w);
      } while (w !== v);
      if (comp.length > 1) sccs.push(comp.sort());
    }
  };

  for (const v of nodes) {
    if (!indices.has(v)) strongconnect(v);
  }
  return sccs;
}

function checkAxis1(root, ratchet, guiGraph, requireCargo) {
  const failures = [];
  const notes = [];

  // 1a. Rust Crate DAG check
  const { source, graph } = loadCrateGraph(root, requireCargo);
  for (const isolated of ["crossagents-core", "crossagents-link"]) {
    const entry = graph.get(isolated);
    if (!entry) {
      failures.push(`Rust DAG: missing workspace crate '${isolated}'`);
    } else if (entry.all.size > 0) {
      failures.push(`Rust DAG: '${isolated}' must have 0 workspace deps, found [${[...entry.all].join(", ")}]`);
    }
  }
  for (const crate of [
    "crossagents-api-types",
    "crossagents-store-sqlite",
    "crossagents-orchestrator",
    "crossagents-drivers",
    "crossagents-plugins",
  ]) {
    const entry = graph.get(crate);
    if (entry?.all.has("crossagents-hub")) {
      failures.push(`Rust DAG: '${crate}' must NEVER depend on 'crossagents-hub'`);
    }
  }
  // Forbidden resurrection check for deleted subordinate-node cluster
  for (const legacyPath of [
    "crates/node",
    "crates/node-proto",
    "crates/hub/src/nodes",
    "crates/hub/src/api/nodes.rs",
    "crates/cli/src/cmd/node.rs",
    "apps/gui/src/nodes.ts",
  ]) {
    if (existsSync(resolve(root, legacyPath))) {
      failures.push(`Forbidden legacy resurrection: '${legacyPath}' must not exist (subordinate-node architecture deleted)`);
    }
  }
  for (const legacyCrate of ["crossagents-node", "crossagents-node-proto"]) {
    if (graph.has(legacyCrate)) {
      failures.push(`Forbidden legacy resurrection: workspace crate '${legacyCrate}' must not exist`);
    }
  }
  // Cycle check on normal crate dependencies
  const visiting = new Set();
  const visited = new Set();
  const dfsCrate = (name, trail) => {
    if (visiting.has(name)) {
      failures.push(`Rust DAG cycle: ${[...trail, name].join(" -> ")}`);
      return;
    }
    if (visited.has(name)) return;
    visiting.add(name);
    for (const dep of graph.get(name)?.normal || []) {
      dfsCrate(dep, [...trail, name]);
    }
    visiting.delete(name);
    visited.add(name);
  };
  for (const name of graph.keys()) dfsCrate(name, []);

  // 1b. TS/TSX Tarjan Cycle Detector (production graph)
  const prodFiles = guiGraph.allTsFiles.filter((f) => !/\.test\.tsx?$/.test(f));
  const prodSet = new Set(prodFiles);
  const sccs = tarjanScc(prodFiles, guiGraph.adj, prodSet);
  checkScalarRatchet(failures, notes, "TS Tarjan SCC cycles", sccs.length, ratchet.axis1.tsCycles);

  // 1c. No Deep Imports (Public Barrel Encapsulation)
  const barrels = [
    { name: "features/browser", prefix: "apps/gui/src/features/browser/", allowed: new Set(["apps/gui/src/features/browser/index.ts"]) },
    { name: "features/files", prefix: "apps/gui/src/features/files/", allowed: new Set(["apps/gui/src/features/files/index.ts"]) },
    { name: "features/session", prefix: "apps/gui/src/features/session/", allowed: new Set(["apps/gui/src/features/session/index.ts"]) },
    { name: "features/home", prefix: "apps/gui/src/features/home/", allowed: new Set(["apps/gui/src/features/home/index.ts"]) },
    { name: "features/connection", prefix: "apps/gui/src/features/connection/", allowed: new Set(["apps/gui/src/features/connection/index.ts"]) },
    { name: "features/hosts", prefix: "apps/gui/src/features/hosts/", allowed: new Set(["apps/gui/src/features/hosts/index.ts"]) },
    { name: "features/conversation-list", prefix: "apps/gui/src/features/conversation-list/", allowed: new Set(["apps/gui/src/features/conversation-list/index.ts"]) },
    { name: "features/wait", prefix: "apps/gui/src/features/wait/", allowed: new Set(["apps/gui/src/features/wait/index.ts"]) },
    { name: "remote/transport", prefix: "apps/gui/src/remote/transport/", allowed: new Set(["apps/gui/src/remote/transport/index.ts"]) },
  ];
  for (const barrel of barrels) {
    let count = 0;
    const hits = [];
    for (const f of prodFiles) {
      if (f.startsWith(barrel.prefix)) continue;
      for (const target of guiGraph.adj.get(f) || []) {
        if (target.startsWith(barrel.prefix) && !barrel.allowed.has(target)) {
          count++;
          hits.push(`${f} -> ${target}`);
        }
      }
    }
    const limit = ratchet.axis1.deepImports[barrel.name] ?? 0;
    if (count > limit) {
      failures.push(`Deep imports into ${barrel.name} (${count} > ${limit}): ${hits.join(", ")}`);
    } else if (count < limit) {
      notes.push(`Deep imports into ${barrel.name}: improved ${limit} -> ${count}`);
    }
  }

  // 1d. Multi-Platform Monorepo Layer Boundaries (packages/{protocol,core,ui} + apps/{desktop,mobile,web})
  const multiPlatformViolations = checkMultiPlatformBoundaries(root, failures);

  // 1e. Rust pub(super) Encapsulation check across ALL 7 crates/hub/src/ domain subdirectories
  const pubDeclRe = /^\s*pub\s+(?:async\s+)?(?:fn|struct|enum|trait|type|const|static)\b/gm;
  const pubSummary = {};
  for (const dom of ["api", "runtime", "accounts", "transport", "workspace", "plugins", "network"]) {
    const files = walkFiles(root, `crates/hub/src/${dom}`, (p) => p.endsWith(".rs") && !p.endsWith("/mod.rs") && !isRustTestFile(p));
    let count = 0;
    for (const f of files) {
      const prod = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
      count += (prod.match(pubDeclRe) || []).length;
    }
    pubSummary[dom] = count;
    checkScalarRatchet(failures, notes, `Hub '${dom}' bare pub leaks`, count, ratchet.axis1.hubPubLeaks[dom] ?? 0);
  }

  // 1f. Coupling Budgets: Fan-Out (> 12) and Cross-Feature Fan-In (> 2)
  const maxFanOut = ratchet.axis1.tsMaxFanOut;
  const fanOutOver = {};
  for (const f of prodFiles) {
    const count = [...(guiGraph.adj.get(f) || [])].filter((t) => prodSet.has(t)).length;
    if (count > maxFanOut) fanOutOver[f] = count;
  }
  checkMapRatchet(failures, notes, `TS fan-out > ${maxFanOut}`, fanOutOver, ratchet.axis1.tsFanOutOver12, maxFanOut);

  const maxFeatureFanIn = ratchet.axis1.tsMaxFeatureFanIn;
  const featureFanInOver = {};
  for (const f of prodFiles) {
    const m = f.match(/^apps\/gui\/src\/features\/([^/]+)\//);
    if (!m) continue;
    const feat = m[1];
    const callers = [...(guiGraph.rev.get(f) || [])].filter((c) => {
      if (!prodSet.has(c)) return false;
      const cm = c.match(/^apps\/gui\/src\/features\/([^/]+)\//);
      return !cm || cm[1] !== feat;
    });
    if (callers.length > maxFeatureFanIn) featureFanInOver[f] = callers.length;
  }
  checkMapRatchet(
    failures,
    notes,
    `Cross-feature fan-in > ${maxFeatureFanIn}`,
    featureFanInOver,
    ratchet.axis1.tsFeatureFanInOver2,
    maxFeatureFanIn,
  );

  return {
    failures,
    notes,
    summary: `crates=${graph.size} (${source}), tsCycles=${sccs.length}, multiPlatformViolations=${multiPlatformViolations}, pubLeaks=${JSON.stringify(pubSummary)}, fanOut>${maxFanOut}=${Object.keys(fanOutOver).length}, featFanIn>${maxFeatureFanIn}=${Object.keys(featureFanInOver).length}`,
  };
}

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

function checkAxis2(root, ratchet, guiGraph) {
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

function snakeToCamel(name) {
  return name.replace(/^_+/, "").replace(/_([a-z0-9])/g, (_, ch) => ch.toUpperCase());
}

function splitTopLevel(src, sep = ",", { trackAngles = false, rust = false } = {}) {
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

function findMatchingDelim(src, openIdx, openCh, closeCh, { rust = false, ignoreArrowGt = false } = {}) {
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

function parseRustTauriCommands(root, rustSrcDir) {
  const files = walkFiles(root, rustSrcDir, (p) => p.endsWith(".rs") && !isRustTestFile(p));
  const registered = new Set();
  const commands = new Map();

  for (const f of files) {
    const clean = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });

    // Registered commands in tauri::generate_handler![ ... ]
    const handlerRe = /tauri::generate_handler!\s*\[([\s\S]*?)\]/g;
    let hm;
    while ((hm = handlerRe.exec(clean)) !== null) {
      for (const rawEntry of hm[1].split(",")) {
        const entry = rawEntry.trim();
        if (!entry) continue;
        const cmdName = entry.split("::").pop()?.trim();
        if (cmdName) registered.add(cmdName);
      }
    }

    // #[tauri::command] fn definitions
    const cmdAttrRe = /#\[tauri::command(?:\(([^)]*)\))?\]/g;
    let am;
    while ((am = cmdAttrRe.exec(clean)) !== null) {
      const attrArgs = am[1] ?? "";
      const keepSnake = /rename_all\s*=\s*"snake_case"/.test(attrArgs);
      let pos = am.index + am[0].length;
      // Skip whitespace and any intervening #[...] attributes
      while (pos < clean.length) {
        while (pos < clean.length && /\s/.test(clean[pos])) pos++;
        if (clean[pos] === "#" && clean[pos + 1] === "[") {
          const endAttr = findMatchingDelim(clean, pos + 1, "[", "]", { rust: true });
          if (endAttr === -1) break;
          pos = endAttr + 1;
          continue;
        }
        break;
      }
      const fnMatch = clean
        .slice(pos)
        .match(/^(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([a-zA-Z_][a-zA-Z0-9_]*)\s*(?:<[^>]*>)?\s*\(/);
      if (!fnMatch) continue;
      const fnName = fnMatch[1];
      const openParen = pos + fnMatch[0].length - 1;
      const closeParen = findMatchingDelim(clean, openParen, "(", ")", { rust: true });
      if (closeParen === -1) continue;

      const paramList = clean.slice(openParen + 1, closeParen);
      const params = new Map();
      for (const rawParam of splitTopLevel(paramList, ",", { trackAngles: true, rust: true })) {
        let p = rawParam.trim();
        if (!p) continue;
        // Strip leading parameter attributes like #[allow(...)]
        while (p.startsWith("#[")) {
          const end = findMatchingDelim(p, 1, "[", "]", { rust: true });
          if (end === -1) break;
          p = p.slice(end + 1).trim();
        }
        const colonIdx = p.indexOf(":");
        if (colonIdx === -1) continue;
        const rustName = p.slice(0, colonIdx).trim().replace(/^mut\s+/, "").trim();
        const rustType = p.slice(colonIdx + 1).trim();
        const cleanType = rustType.replace(/^&(?:'[a-zA-Z0-9_]+\s+)?(?:mut\s+)?/, "").trim();
        if (/^(?:(?:tauri::)?(?:ipc::)?)(?:State|AppHandle|Window|Webview|WebviewWindow|Request)\b/.test(cleanType)) {
          continue;
        }
        const optional = /^(?:(?:std|core)::option::)?Option\s*</.test(cleanType);
        const jsName = keepSnake ? rustName : snakeToCamel(rustName);
        params.set(jsName, { rustName, optional, type: rustType });
      }
      commands.set(fnName, { file: f, params });
    }
  }

  return { registered, commands };
}

function parseTsIpcCalls(src, fnNames) {
  const clean = stripComments(src, { backticks: true });
  const calls = [];
  const fnRe = new RegExp(`\\b(${fnNames.join("|")})\\b`, "g");
  let m;
  while ((m = fnRe.exec(clean)) !== null) {
    // Skip function declarations like `function switchConnection(...)`
    const before = clean.slice(Math.max(0, m.index - 20), m.index);
    if (/\bfunction\s+$/.test(before)) continue;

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

    const args = splitTopLevel(clean.slice(pos + 1, closeParen), ",").map((s) => s.trim());
    const cmdMatch = args[0]?.match(/^["']([^"']+)["']$/);
    if (!cmdMatch) continue;
    const command = cmdMatch[1];

    const second = args[1] ?? "";
    const keys = new Set();
    let hasSpread = false;
    if (second === "") {
      // No args object passed (equivalent to {})
    } else if (second.startsWith("{") && second.endsWith("}")) {
      const entries = splitTopLevel(second.slice(1, -1), ",");
      for (const rawEntry of entries) {
        const entry = rawEntry.trim();
        if (!entry) continue;
        if (entry.startsWith("...")) {
          hasSpread = true;
          continue;
        }
        const kv = entry.match(/^(?:["']([^"']+)["']|([A-Za-z_$][A-Za-z0-9_$]*))\s*:/);
        if (kv) {
          keys.add(kv[1] || kv[2]);
          continue;
        }
        const short = entry.match(/^([A-Za-z_$][A-Za-z0-9_$]*)$/);
        if (short) keys.add(short[1]);
      }
    } else {
      // Forwarding wrapper with a dynamic args identifier
      continue;
    }

    calls.push({ fn: m[1], command, keys, hasSpread });
  }
  return calls;
}

/**
 * Axis 3d: Statically verifies TS->Rust Tauri IPC command names and parameter contracts
 * across both Desktop (`tauriBridge.ts` <-> `apps/gui/src-tauri/src`) and Android
 * (`nativeBridge.ts` <-> `apps/android/src-tauri/src`).
 */
export function checkTauriIpcContracts(root = DEFAULT_ROOT) {
  const pairs = [
    {
      label: "desktop",
      rustDir: "apps/gui/src-tauri/src",
      tsFile: "apps/gui/src/tauriBridge.ts",
      fnNames: ["invoke", "switchConnection", "changeConnection"],
    },
    {
      label: "android",
      rustDir: "apps/android/src-tauri/src",
      tsFile: "apps/gui/src/remote/nativeBridge.ts",
      fnNames: ["invoke"],
    },
  ];

  const failures = [];
  let checkedCalls = 0;
  const counts = {};

  for (const pair of pairs) {
    const absRust = resolve(root, pair.rustDir);
    const absTs = resolve(root, pair.tsFile);
    if (!existsSync(absRust) || !existsSync(absTs)) {
      failures.push(`IPC contract (${pair.label}): missing '${!existsSync(absRust) ? pair.rustDir : pair.tsFile}'`);
      continue;
    }
    const { registered, commands } = parseRustTauriCommands(root, pair.rustDir);
    const tsSrc = readFileSync(absTs, "utf8");
    const calls = parseTsIpcCalls(tsSrc, pair.fnNames);
    counts[pair.label] = { registered: registered.size, calls: calls.length };

    if (registered.size === 0) {
      failures.push(`IPC contract (${pair.label}): no commands found in tauri::generate_handler! under ${pair.rustDir}`);
    }
    if (calls.length === 0) {
      failures.push(`IPC contract (${pair.label}): no static IPC calls found in ${pair.tsFile}`);
    }

    for (const cmd of registered) {
      if (!commands.has(cmd)) {
        failures.push(`IPC contract (${pair.label}): handler '${cmd}' in generate_handler! has no matching #[tauri::command] fn`);
      }
    }

    for (const call of calls) {
      checkedCalls++;
      if (!registered.has(call.command)) {
        failures.push(`IPC contract (${pair.label}): ${pair.tsFile} invokes '${call.command}', which is not registered in tauri::generate_handler!`);
        continue;
      }
      const def = commands.get(call.command);
      if (!def || call.hasSpread) continue;

      for (const [jsName, param] of def.params) {
        if (!param.optional && !call.keys.has(jsName)) {
          failures.push(
            `IPC contract (${pair.label}): ${pair.tsFile} invokes '${call.command}' missing required param '${jsName}' (Rust: ${param.rustName}: ${param.type})`,
          );
        }
      }
      for (const key of call.keys) {
        if (!def.params.has(key)) {
          failures.push(
            `IPC contract (${pair.label}): ${pair.tsFile} invokes '${call.command}' with unknown param '${key}' (expected: [${[...def.params.keys()].join(", ")}])`,
          );
        }
      }
    }
  }

  return { ok: failures.length === 0, failures, checkedCalls, counts };
}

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

/**
 * Axis 3f: Zero Legacy Compatibility Shims (v1 migrations, 3-endpoint fallback counting,
 * legacy single-remote IPC commands and Connection/ConnectionState fields).
 */
export function checkLegacyCompat(root = DEFAULT_ROOT) {
  const failures = [];

  const bannedGlobal = [
    { label: "SavedV1 storage migration", re: /\bSavedV1\b/ },
    { label: "migrate_v1 storage migration", re: /\bmigrate_v1\b/ },
    { label: "remote-v1.json migration path", re: /remote-v1\.json/ },
    { label: "PAIRING_KEY_V1 storage migration", re: /\bPAIRING_KEY_V1\b/ },
    { label: "crossagents.mobile.pairing.v1 migration", re: /crossagents\.mobile\.pairing\.v1/ },
    { label: "legacy IPC command connection_use", re: /\bconnection_use\b/ },
    { label: "legacy IPC command connection_reconnect", re: /\bconnection_reconnect\b/ },
    { label: "legacy IPC command connection_forget", re: /\bconnection_forget\b/ },
    { label: "deleted local host coupling LOCAL_HOST_ID", re: /\bLOCAL_HOST_ID\b/ },
    { label: "deleted local alias shim local_alias", re: /\blocal_alias\b/ },
    { label: "deleted name-vs-id shim isAgent()", re: /\bisAgent\s*\(/ },
    { label: "deleted name-vs-id shim matchesAgentRef", re: /\bmatchesAgentRef\b/ },
    { label: "deleted local alias helper renameHubRecord", re: /\brenameHubRecord\b/ },
    { label: "deleted dual-split helper openBeside", re: /\bopenBeside\b/ },
    { label: "deleted profile type AgentProfile", re: /\bAgentProfile\b/ },
    { label: "deleted node enum DeviceKind::Node", re: /\bDeviceKind::Node\b/ },
  ];

  const prodRust = walkFiles(root, "apps/gui/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p));
  const prodTs = walkFiles(root, "apps/gui/src", (p) => /\.(ts|tsx)$/.test(p) && !/\.test\.tsx?$/.test(p));

  for (const f of [...prodRust, ...prodTs]) {
    const isRust = f.endsWith(".rs");
    const raw = readFileSync(resolve(root, f), "utf8");
    const clean = stripComments(isRust ? rustProdCode(raw) : raw, { backticks: !isRust, rust: isRust });
    for (const rule of bannedGlobal) {
      if (rule.re.test(clean)) {
        failures.push(`Legacy compat (${rule.label}) forbidden in ${f}`);
      }
    }
  }

  // Ban 3-endpoint legacy fallback counting inside desktop & mobile remote polling modules.
  const remotePollFiles = [
    ...walkFiles(root, "apps/gui/src-tauri/src/remote", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "apps/gui/src/remote", (p) => /\.(ts|tsx)$/.test(p) && !/\.test\.tsx?$/.test(p)),
  ];
  const bannedFallback = [
    { label: "legacy 3-endpoint fallback /v1/questions", re: /["'`]\/v1\/questions["'`]/ },
    { label: "legacy 3-endpoint fallback /v1/runs", re: /["'`]\/v1\/runs["'`]/ },
    { label: "legacy 3-endpoint fallback /v1/agents", re: /["'`]\/v1\/agents["'`]/ },
    { label: "legacy fallback helper parseSlotCounts", re: /\bparseSlotCounts\b/ },
  ];
  for (const f of remotePollFiles) {
    const isRust = f.endsWith(".rs");
    const raw = readFileSync(resolve(root, f), "utf8");
    const clean = stripComments(isRust ? rustProdCode(raw) : raw, { backticks: !isRust, rust: isRust });
    for (const rule of bannedFallback) {
      if (rule.re.test(clean)) {
        failures.push(`Legacy compat (${rule.label}) forbidden in ${f}`);
      }
    }
  }

  // Ban legacy single-remote fields on desktop Rust Connection struct.
  const rustTypesPath = resolve(root, "apps/gui/src-tauri/src/remote/types.rs");
  if (existsSync(rustTypesPath)) {
    const clean = stripComments(rustProdCode(readFileSync(rustTypesPath, "utf8")), { rust: true });
    const m = clean.match(/pub\s+struct\s+Connection\s*\{([\s\S]*?)\}/);
    if (m) {
      for (const field of ["mode", "remote", "tunnel"]) {
        if (new RegExp(`\\b${field}\\s*:`).test(m[1])) {
          failures.push(`Legacy compat (single-remote field '${field}') forbidden on Connection in apps/gui/src-tauri/src/remote/types.rs`);
        }
      }
    }
  }

  // Ban legacy single-remote fields on TS ConnectionState & legacy methods on CrossAgentsBridge.connection.
  const bridgeDtsPath = resolve(root, "apps/gui/src/bridge.d.ts");
  if (existsSync(bridgeDtsPath)) {
    const clean = stripComments(readFileSync(bridgeDtsPath, "utf8"), { backticks: true });
    const connStateIdx = clean.indexOf("export type ConnectionState");
    if (connStateIdx !== -1) {
      const braceStart = clean.indexOf("{", connStateIdx);
      const braceEnd = braceStart !== -1 ? findMatchingDelim(clean, braceStart, "{", "}") : -1;
      if (braceStart !== -1 && braceEnd !== -1) {
        const body = clean.slice(braceStart + 1, braceEnd);
        for (const field of ["mode", "remote", "tunnel"]) {
          if (new RegExp(`\\b${field}\\??\\s*:`).test(body)) {
            failures.push(`Legacy compat (single-remote field '${field}') forbidden on ConnectionState in apps/gui/src/bridge.d.ts`);
          }
        }
      }
    }
    const connPropMatch = clean.match(/\bconnection\??\s*:\s*\{/);
    if (connPropMatch && connPropMatch.index !== undefined) {
      const braceStart = clean.indexOf("{", connPropMatch.index);
      const braceEnd = findMatchingDelim(clean, braceStart, "{", "}");
      if (braceEnd !== -1) {
        const body = clean.slice(braceStart + 1, braceEnd);
        for (const method of ["use", "reconnect", "forget"]) {
          if (new RegExp(`\\b${method}\\??\\s*\\(`).test(body)) {
            failures.push(`Legacy compat (single-remote method '${method}()') forbidden on CrossAgentsBridge.connection in apps/gui/src/bridge.d.ts`);
          }
        }
      }
    }
  }

  return { ok: failures.length === 0, failures };
}

/**
 * Axis 6d: Detects banned legacy subordinate-node/hub copy (`中心`, `远端执行节点`) in
 * comment-stripped production TS/TSX or Rust source.
 */
export function checkLegacyTerminology(src, file = "<input>", { isRust = false } = {}) {
  const prod = isRust ? rustProdCode(src) : src;
  const clean = stripComments(prod, { backticks: !isRust, rust: isRust });
  const violations = [];
  const bannedRe = /中心|远端执行节点/g;
  let m;
  while ((m = bannedRe.exec(clean)) !== null) {
    const line = clean.slice(0, m.index).split("\n").length;
    violations.push(`Legacy terminology '${m[0]}' in ${file}:${line}`);
  }
  return violations;
}

/**
 * Axis 3a helper: parses registered Axum routes across `crates/hub/src/` and verifies
 * every static `(METHOD, /v1/...)` call in `apps/gui/src/api.ts` maps to a real Hub route.
 */
export function checkApiRouteParity(root = DEFAULT_ROOT) {
  const failures = [];
  const normalizePath = (raw) =>
    raw
      .replace(/\$\{[^}]*\?[^}]*\}/g, "")
      .split("?")[0]
      .replace(/\$\{[^}]+\}/g, "{}")
      .replace(/\{[^}]+\}/g, "{}")
      .replace(/\/+/g, "/")
      .replace(/\/$/, "");

  const hubRoutes = new Set();
  const hubFiles = walkFiles(root, "crates/hub/src", (p) => p.endsWith(".rs") && !isRustTestFile(p));
  for (const f of hubFiles) {
    const clean = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
    const routeRe = /\.route\s*\(\s*"(\/v1\/[^"]*)"\s*,/g;
    let m;
    while ((m = routeRe.exec(clean)) !== null) {
      const path = normalizePath(m[1]);
      const openIdx = clean.indexOf("(", m.index);
      const closeIdx = findMatchingDelim(clean, openIdx, "(", ")", { rust: true });
      if (closeIdx === -1) continue;
      const body = clean.slice(m.index + m[0].length, closeIdx);
      for (const method of ["get", "post", "put", "patch", "delete"]) {
        if (new RegExp(`(?:^|[^a-zA-Z0-9_])${method}\\s*\\(`).test(body)) {
          hubRoutes.add(`${method.toUpperCase()} ${path}`);
        }
      }
    }
  }

  const readPathLiteral = (src, startIdx) => {
    const q = src[startIdx];
    if (q === '"' || q === "'") {
      let i = startIdx + 1;
      while (i < src.length && src[i] !== q) {
        if (src[i] === "\\") i += 2;
        else i++;
      }
      return src.slice(startIdx + 1, i);
    }
    if (q !== "`") return null;
    let out = "";
    let i = startIdx + 1;
    while (i < src.length && src[i] !== "`") {
      if (src[i] === "\\" && i + 1 < src.length) {
        out += src.slice(i, i + 2);
        i += 2;
        continue;
      }
      if (src[i] === "$" && src[i + 1] === "{") {
        const end = findMatchingDelim(src, i + 1, "{", "}");
        if (end === -1) break;
        const inner = src.slice(i + 2, end).trim();
        if (inner === "scopePath(scope)") out += "${scopePath(scope)}";
        else if (inner.includes("?")) out += "";
        else out += "{}";
        i = end + 1;
        continue;
      }
      out += src[i++];
    }
    return out;
  };

  const apiPath = resolve(root, "apps/gui/src/api.ts");
  let checkedCalls = 0;
  if (existsSync(apiPath) && hubRoutes.size > 0) {
    const clean = stripComments(readFileSync(apiPath, "utf8"), { backticks: false });
    const reqRe = /\brequest\s*(?:<[^>]*>)?\s*\(\s*"(GET|POST|PUT|PATCH|DELETE)"\s*,\s*/g;
    let m;
    while ((m = reqRe.exec(clean)) !== null) {
      const method = m[1];
      const rawExpr = readPathLiteral(clean, m.index + m[0].length);
      if (!rawExpr) continue;
      const expanded = rawExpr.startsWith("${scopePath(scope)}")
        ? [
            `/v1/agents/{}${rawExpr.slice("${scopePath(scope)}".length)}`,
            `/v1/runs/{}${rawExpr.slice("${scopePath(scope)}".length)}`,
            `/v1/runs/{}/tasks/{}${rawExpr.slice("${scopePath(scope)}".length)}`,
          ]
        : [rawExpr];
      for (const candidate of expanded) {
        const norm = normalizePath(candidate);
        if (!norm.startsWith("/v1/")) continue;
        checkedCalls++;
        const key = `${method} ${norm}`;
        if (!hubRoutes.has(key)) {
          failures.push(`API route parity: apps/gui/src/api.ts calls '${key}', which is not registered in crates/hub/src/`);
        }
      }
    }
  }

  return { ok: failures.length === 0, failures, hubRouteCount: hubRoutes.size, checkedCalls };
}

export function checkApiVersionParity(root = DEFAULT_ROOT) {
  const failures = [];
  const rustRel = "crates/api-types/src/devices.rs";
  const guiRel = "apps/gui/src/hubEvents.ts";
  const rustPath = resolve(root, rustRel);
  const guiPath = resolve(root, guiRel);
  if (!existsSync(rustPath)) {
    failures.push(`API version parity: missing ${rustRel}`);
    return { ok: false, failures };
  }
  if (!existsSync(guiPath)) {
    failures.push(`API version parity: missing ${guiRel}`);
    return { ok: false, failures };
  }
  const rustVer = readFileSync(rustPath, "utf8").match(/pub\s+const\s+API_VERSION:\s*&str\s*=\s*"([^"]+)"/)?.[1];
  const guiVer = readFileSync(guiPath, "utf8").match(/export\s+const\s+API_VERSION\s*=\s*"([^"]+)"/)?.[1];
  if (!rustVer) failures.push(`API version parity: cannot parse API_VERSION in ${rustRel}`);
  if (!guiVer) failures.push(`API version parity: cannot parse API_VERSION in ${guiRel}`);
  if (rustVer && guiVer && rustVer !== guiVer) {
    failures.push(`API version parity: ${rustRel} (${rustVer}) !== ${guiRel} (${guiVer})`);
  }
  return { ok: failures.length === 0, failures, rustVer, guiVer };
}

function checkAxis3(root, ratchet, guiGraph) {
  const failures = [];
  const notes = [];

  const apiVer = checkApiVersionParity(root);
  failures.push(...apiVer.failures);

  // 3a. API Route Parity & Deleted Artifact / Endpoint Resurrection Guards
  const deletedArtifacts = [
    "crates/hub/src/transport/webrtc.rs",
    "apps/gui/src/remote/webrtc.ts",
    "apps/gui/src/remote/transport/hybridTransport.ts",
    "apps/gui/shared/hub-routes.json",
    "apps/gui/src-tauri/src/startup.rs",
    "apps/gui/src-tauri/src/routes.rs",
    "apps/gui/src/lib/perspective.ts",
    "apps/gui/src/lib/usePerspective.ts",
    "apps/gui/src/lib/hubControl.ts",
    "apps/gui/src/views/Git.tsx",
    "apps/gui/src/features/session/SingleSessionInspector.tsx",
    "apps/gui/src/features/session/ProfileDialog.tsx",
    "apps/gui/src/views/ProfileEditor.tsx",
    "apps/gui/src/strips.tsx",
    "packages/protocol/bindings/AgentProfile.ts",
    "packages/protocol/bindings/Role.ts",
    "packages/protocol/bindings/ModelSwitch.ts",
    "packages/ui",
  ];
  for (const df of deletedArtifacts) {
    if (existsSync(resolve(root, df))) {
      failures.push(`Deleted artifact guard: removed file '${df}' must not return`);
    }
  }

  const routeParity = checkApiRouteParity(root);
  failures.push(...routeParity.failures);

  const forbiddenRoutes = [
    /\/v1\/extensions\b/,
    /\/v1\/avatars\b/,
    /\/v1\/agents\/[^/]+\/chat\b/,
    /\/v1\/agents\/[^/]+\/profile\b/,
    /\/v1\/devices\/\{[^}]+\}\/name\b/,
    /\/v1\/nodes\b/,
    /\/v1\/link\/webrtc\b/,
  ];
  const routeCheckFiles = [
    "apps/gui/src/api.ts",
    ...walkFiles(root, "crates/hub/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
  ];
  for (const f of routeCheckFiles) {
    const src = readFileSync(resolve(root, f), "utf8");
    const checkSrc = f.endsWith(".rs") ? rustProdCode(src) : src;
    for (const re of forbiddenRoutes) {
      if (re.test(checkSrc)) {
        failures.push(`Route parity: deleted endpoint matching ${re} found in ${f}`);
      }
    }
  }

  // 3b. TS Type Escape Hatch Ratchet
  const prodFiles = guiGraph.allTsFiles.filter((f) => !/\.test\.tsx?$/.test(f));
  const hatches = { any: 0, tsIgnore: 0, tsExpectError: 0, asUnknownAs: 0 };
  for (const f of prodFiles) {
    const clean = stripComments(readFileSync(resolve(root, f), "utf8"), { backticks: true });
    hatches.any += (clean.match(/:\s*any\b/g) || []).length;
    hatches.asUnknownAs += (clean.match(/\bas\s+unknown\s+as\b/g) || []).length;
    // Comments stripped above, so check raw source for @ts-ignore / @ts-expect-error directives.
    const raw = readFileSync(resolve(root, f), "utf8");
    hatches.tsIgnore += (raw.match(/@ts-ignore\b/g) || []).length;
    hatches.tsExpectError += (raw.match(/@ts-expect-error\b/g) || []).length;
  }
  for (const [k, now] of Object.entries(hatches)) {
    checkScalarRatchet(failures, notes, `TS escape hatch '${k}'`, now, ratchet.axis3.tsEscapeHatches[k] ?? 0);
  }

  // 3c. Orphan File Detector
  const seeds = guiGraph.allTsFiles.filter(
    (f) =>
      f === "apps/gui/src/main.tsx" ||
      f.endsWith(".d.ts") ||
      /\.test\.tsx?$/.test(f) ||
      f === "apps/gui/src/remote/wasmStub.ts",
  );
  const visited = new Set();
  const queue = [...seeds];
  while (queue.length > 0) {
    const cur = queue.shift();
    if (visited.has(cur)) continue;
    visited.add(cur);
    for (const nxt of guiGraph.adj.get(cur) || []) {
      if (!visited.has(nxt)) queue.push(nxt);
    }
  }
  const orphans = guiGraph.allTsFiles.filter((f) => !visited.has(f));
  checkScalarRatchet(failures, notes, "TS orphan files", orphans.length, ratchet.axis3.tsOrphanFiles);

  // Scan all .css / .module.css files under apps/gui/src/ to catch unimported stylesheet rot.
  const allCssFiles = walkFiles(root, "apps/gui/src", (p) => p.endsWith(".css"));
  const cssSet = new Set(allCssFiles);
  const importedCss = new Set();
  for (const f of visited) {
    const { specs } = extractImportSpecifiers(readFileSync(resolve(root, f), "utf8"));
    for (const rawSpec of specs) {
      const spec = rawSpec.replace(/[?#].*$/, "");
      if (!spec.startsWith(".") || !spec.endsWith(".css")) continue;
      const target = posix.normalize(posix.join(posix.dirname(f), spec));
      if (cssSet.has(target)) importedCss.add(target);
    }
  }
  const indexHtmlPath = resolve(root, "apps/gui/index.html");
  if (existsSync(indexHtmlPath)) {
    const html = readFileSync(indexHtmlPath, "utf8");
    for (const m of html.matchAll(/(?:href|src)=["']([^"']+\.css)["']/g)) {
      const clean = m[1].replace(/^\//, "");
      const target = posix.normalize(posix.join("apps/gui", clean));
      if (cssSet.has(target)) importedCss.add(target);
    }
  }
  const cssQueue = [...importedCss];
  while (cssQueue.length > 0) {
    const cur = cssQueue.shift();
    const cssSrc = readFileSync(resolve(root, cur), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    for (const m of cssSrc.matchAll(/@import\s+(?:url\(\s*)?["']([^"']+)["']\s*\)?/g)) {
      const spec = m[1].replace(/[?#].*$/, "");
      if (!spec.startsWith(".")) continue;
      const target = posix.normalize(posix.join(posix.dirname(cur), spec));
      if (cssSet.has(target) && !importedCss.has(target)) {
        importedCss.add(target);
        cssQueue.push(target);
      }
    }
  }
  const cssOrphans = allCssFiles.filter((f) => !importedCss.has(f));
  for (const f of cssOrphans) {
    failures.push(`CSS orphan file: ${f} is not imported anywhere in apps/gui/src/`);
  }

  // 3d. Cross-Boundary Tauri IPC Contract Parity (Desktop + Android)
  const ipc = checkTauriIpcContracts(root);
  failures.push(...ipc.failures);

  // 3e. No Raw serde_json::Value Hub Payload Guessing in apps/gui/src-tauri/src/remote/
  const remoteRsFiles = walkFiles(root, "apps/gui/src-tauri/src/remote", (p) => p.endsWith(".rs") && !isRustTestFile(p));
  let rawJsonValueHits = 0;
  for (const f of remoteRsFiles) {
    const prod = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
    if (/\bserde_json::Value\b/.test(prod) || /use\s+serde_json::\{[^}]*\bValue\b/.test(prod)) {
      rawJsonValueHits++;
      failures.push(`Typed boundary: ${f} must not parse Hub payloads via raw serde_json::Value`);
    }
  }

  // 3f. Zero Legacy Compatibility Shims (v1 migrations, 3-endpoint fallbacks, single-remote commands/fields)
  const legacyCompat = checkLegacyCompat(root);
  failures.push(...legacyCompat.failures);

  return {
    failures,
    notes,
    summary: `hubRoutes=${routeParity.hubRouteCount}, apiCalls=${routeParity.checkedCalls}, ipcCalls=${ipc.checkedCalls}, remoteRawJson=${rawJsonValueHits}, legacyCompat=${legacyCompat.failures.length}, hatches=${JSON.stringify(hatches)}, orphans=${orphans.length}, cssOrphans=${cssOrphans.length}`,
  };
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

function checkAxis4(root, ratchet, guiGraph) {
  const failures = [];
  const notes = [];

  // 4a. No naked reqwest::Client::new() in hub/drivers
  const reqwestSummary = {};
  for (const crateDir of ["crates/hub/src", "crates/drivers/src"]) {
    const files = walkFiles(root, crateDir, (p) => p.endsWith(".rs") && !isRustTestFile(p));
    let count = 0;
    for (const f of files) {
      const prod = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
      count += (prod.match(/reqwest::Client::new\s*\(/g) || []).length;
    }
    reqwestSummary[crateDir] = count;
    checkScalarRatchet(
      failures,
      notes,
      `Naked reqwest::Client::new() in ${crateDir}`,
      count,
      ratchet.axis4.nakedReqwestClientNew[crateDir] ?? 0,
    );
  }

  // 4b. Production .unwrap() ratchet
  const unwrapSummary = {};
  for (const crateDir of ["crates/hub/src", "crates/orchestrator/src", "crates/drivers/src"]) {
    const files = walkFiles(root, crateDir, (p) => p.endsWith(".rs") && !isRustTestFile(p));
    let count = 0;
    for (const f of files) {
      const prod = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
      count += (prod.match(/\.unwrap\(\)/g) || []).length;
    }
    unwrapSummary[crateDir] = count;
    checkScalarRatchet(
      failures,
      notes,
      `Production .unwrap() in ${crateDir}`,
      count,
      ratchet.axis4.rustProdUnwraps[crateDir] ?? 0,
    );
  }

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
    summary: `reqwestNew=${JSON.stringify(reqwestSummary)}, unwraps=${JSON.stringify(unwrapSummary)}, eventReset=${totalEventReset}, unstableSyncStores=${unstableSyncStores}`,
  };
}

function checkAxis5(root, ratchet) {
  const failures = [];
  const notes = [];

  // 5a. Immutable SQLite Migrations SHA-256 lock
  const migrationFiles = walkFiles(root, "crates/store-sqlite/migrations", (p) => p.endsWith(".sql")).map((p) =>
    posix.basename(p),
  );
  for (const [name, expectedHash] of Object.entries(ratchet.axis5.migrationsSha256)) {
    const abs = resolve(root, "crates/store-sqlite/migrations", name);
    if (!existsSync(abs)) {
      failures.push(`SQLite migration missing: ${name}`);
      continue;
    }
    const actualHash = createHash("sha256").update(readFileSync(abs)).digest("hex");
    if (actualHash !== expectedHash) {
      failures.push(`Immutable SQLite migration '${name}' was modified! expected=${expectedHash.slice(0, 12)} actual=${actualHash.slice(0, 12)}`);
    }
  }

  // 5b. No unindexed WHERE json_extract regression in crates/store-sqlite/src/
  const sqliteSrcFiles = walkFiles(root, "crates/store-sqlite/src", (p) => p.endsWith(".rs") && !isRustTestFile(p));
  let whereJsonExtract = 0;
  for (const f of sqliteSrcFiles) {
    const prod = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
    whereJsonExtract += (prod.match(/\bWHERE\b[^;"\n]*\bjson_extract\s*\(/gi) || []).length;
  }
  checkScalarRatchet(
    failures,
    notes,
    "store-sqlite WHERE json_extract",
    whereJsonExtract,
    ratchet.axis5.storeSqliteWhereJsonExtract,
  );

  return {
    failures,
    notes,
    summary: `lockedMigrations=${Object.keys(ratchet.axis5.migrationsSha256).length} (total=${migrationFiles.length}), whereJsonExtract=${whereJsonExtract}`,
  };
}

function checkAxis6(root, guiGraph) {
  const failures = [];

  // 6a. Forbidden legacy mobile CSS files
  for (const legacy of ["apps/gui/src/phone.css", "apps/gui/src/mobile.css"]) {
    if (existsSync(resolve(root, legacy))) {
      failures.push(`Legacy mobile CSS file must not exist: ${legacy}`);
    }
  }

  // 6b. Strict CSP in apps/gui/index.html
  const indexHtml = readFileSync(resolve(root, "apps/gui/index.html"), "utf8");
  const cspMatch = indexHtml.match(/http-equiv="Content-Security-Policy"\s+content="([^"]+)"/i);
  if (!cspMatch) {
    failures.push("apps/gui/index.html missing Content-Security-Policy meta tag");
  } else {
    const csp = cspMatch[1];
    if (csp.includes("crossagents-ext:")) {
      failures.push("apps/gui/index.html CSP must not allow crossagents-ext:");
    }
    for (const directive of ["default-src", "script-src"]) {
      const dm = csp.match(new RegExp(`${directive}\\s+([^;]+)`));
      if (dm && /(?:^|\s)\*(?:\s|$)/.test(dm[1])) {
        failures.push(`apps/gui/index.html CSP ${directive} must not use wildcard '*'`);
      }
    }
  }

  // 6c. No persistent will-change: transform in AppShell.module.css
  const appShellCss = stripComments(readFileSync(resolve(root, "apps/gui/src/app/AppShell.module.css"), "utf8"), {
    lineComments: false,
    blockComments: true,
  });
  if (/will-change\s*:\s*[^;]*transform/i.test(appShellCss)) {
    failures.push("apps/gui/src/app/AppShell.module.css must not use persistent will-change: transform");
  }

  // 6d. Zero legacy "中心" / "远端执行节点" user-facing strings across prod TS/TSX & Rust
  let legacyTermHits = 0;
  const prodTsFiles = guiGraph.allTsFiles.filter((f) => !/\.test\.tsx?$/.test(f));
  for (const f of prodTsFiles) {
    const src = readFileSync(resolve(root, f), "utf8");
    if (!/中心|远端执行节点/.test(src)) continue;
    const hits = checkLegacyTerminology(src, f, { isRust: false });
    legacyTermHits += hits.length;
    failures.push(...hits);
  }
  const prodRustFiles = [
    ...walkFiles(root, "crates", (p) => /\/src\//.test(p) && p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "apps/gui/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "apps/android/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "apps/android/wasm/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
  ];
  for (const f of prodRustFiles) {
    const src = readFileSync(resolve(root, f), "utf8");
    if (!/中心|远端执行节点/.test(src)) continue;
    const hits = checkLegacyTerminology(src, f, { isRust: true });
    legacyTermHits += hits.length;
    failures.push(...hits);
  }

  return {
    failures,
    notes: [],
    summary: `no phone/mobile.css, strict CSP, no AppShell will-change: transform, legacyTerms=${legacyTermHits}`,
  };
}

function checkAxis7(root, ratchet) {
  const failures = [];

  // 7a. Heavy Test Pyramid Ceiling: crates/mock-agent/tests/*.rs
  const mockTests = walkFiles(root, "crates/mock-agent/tests", (p) => /^crates\/mock-agent\/tests\/[^/]+\.rs$/.test(p));
  let totalLoc = 0;
  for (const f of mockTests) {
    totalLoc += readFileSync(resolve(root, f), "utf8").split("\n").length;
  }
  if (mockTests.length > ratchet.axis7.mockAgentTestMaxFiles) {
    failures.push(`mock-agent tests count ${mockTests.length} exceeds ceiling ${ratchet.axis7.mockAgentTestMaxFiles}`);
  }
  if (totalLoc > ratchet.axis7.mockAgentTestMaxLoc) {
    failures.push(`mock-agent tests LOC ${totalLoc} exceeds ceiling ${ratchet.axis7.mockAgentTestMaxLoc}`);
  }

  // 7b. No large tracked binaries (> 500KB) outside allowlisted brand/icon assets
  const tracked = execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8", maxBuffer: 16 * 1024 * 1024 })
    .split("\0")
    .filter(Boolean);
  const allowlistedAssets = new Set(ratchet.axis7.allowlistedLargeAssets ?? []);
  let largeCount = 0;
  for (const rel of tracked) {
    if (allowlistedAssets.has(rel)) continue;
    const abs = resolve(root, rel);
    if (!existsSync(abs)) continue;
    const size = statSync(abs).size;
    if (size > ratchet.axis7.maxTrackedBinaryBytes) {
      largeCount++;
      failures.push(`Tracked file '${rel}' is ${(size / 1024).toFixed(1)}KB (> ${(ratchet.axis7.maxTrackedBinaryBytes / 1024).toFixed(0)}KB limit)`);
    }
  }

  // 7c. Root Directory Allowlist Guard (keeps repo top-level permanently clean)
  const allowedRoot = new Set(ratchet.axis7.rootAllowlist || []);
  const rootEntries = new Set(tracked.map((rel) => rel.split("/")[0]).filter(Boolean));
  let strayRootCount = 0;
  if (allowedRoot.size > 0) {
    for (const entry of [...rootEntries].sort()) {
      if (!allowedRoot.has(entry)) {
        strayRootCount++;
        failures.push(`Root allowlist: unexpected top-level entry '${entry}' (move under apps/, crates/, packages/, docs/, scripts/, or update scripts/arch-ratchet.json)`);
      }
    }
  }

  return {
    failures,
    notes: [],
    summary: `mockTests=${mockTests.length}/${ratchet.axis7.mockAgentTestMaxFiles} (${totalLoc}/${ratchet.axis7.mockAgentTestMaxLoc} LOC), largeTracked=${largeCount}, rootEntries=${rootEntries.size} (stray=${strayRootCount})`,
  };
}

function checkAxis8(root) {
  const failures = [];

  // 8a. Critical contract test files must exist
  const requiredTests = [
    "crates/hub/tests/hub_purify.rs",
    "apps/gui/src-tauri/src/remote/tests.rs",
    "apps/android/src-tauri/src/pool.rs",
    "apps/gui/src/lib/hostScope.test.ts",
    "apps/gui/src/remote/slotMachine.test.ts",
    "apps/gui/src/remote/remoteBridge.test.ts",
    "apps/gui/scripts/e2e-multihost.mjs",
    "apps/gui/scripts/e2e-real-hub.mjs",
    "scripts/arch-guard.test.mjs",
  ];
  let presentTests = 0;
  for (const rel of requiredTests) {
    if (existsSync(resolve(root, rel))) {
      presentTests++;
    } else {
      failures.push(`Baseline test pyramid: required test file missing '${rel}'`);
    }
  }

  // 8b. apps/gui/package.json must wire remote tests, simulated E2E & real-Hub E2E scripts
  const pkgPath = resolve(root, "apps/gui/package.json");
  if (!existsSync(pkgPath)) {
    failures.push("Baseline test pyramid: missing apps/gui/package.json");
  } else {
    const pkg = JSON.parse(readFileSync(pkgPath, "utf8"));
    const testScript = String(pkg.scripts?.test ?? "");
    if (!testScript.includes("src/remote/*.test.ts")) {
      failures.push("Baseline test pyramid: apps/gui/package.json scripts.test must include 'src/remote/*.test.ts'");
    }
    if (!pkg.scripts?.["test:e2e"]) {
      failures.push("Baseline test pyramid: apps/gui/package.json missing scripts['test:e2e']");
    }
    if (!pkg.scripts?.["test:e2e:real-hub"]) {
      failures.push("Baseline test pyramid: apps/gui/package.json missing scripts['test:e2e:real-hub']");
    }
  }

  // 8c. .github/workflows/ci.yml must run full-crate Rust, Android, Desktop Tauri, WASM, GUI, E2E & Real-Hub E2E tests
  const ciPath = resolve(root, ".github/workflows/ci.yml");
  if (!existsSync(ciPath)) {
    failures.push("Baseline CI wiring: missing .github/workflows/ci.yml");
  } else {
    const ci = readFileSync(ciPath, "utf8");
    const requiredChecks = [
      { label: "Workspace Clippy --all-targets warnings-as-errors", re: /cargo\s+clippy\s+--workspace\s+--all-targets[^\n]*-D\s+warnings/ },
      { label: "Desktop Tauri Clippy warnings-as-errors", re: /cargo\s+clippy\s+--manifest-path\s+apps\/gui\/src-tauri\/Cargo\.toml[^\n]*-D\s+warnings/ },
      { label: "Android Tauri Clippy warnings-as-errors", re: /cargo\s+clippy\s+--manifest-path\s+apps\/android\/src-tauri\/Cargo\.toml[^\n]*-D\s+warnings/ },
      { label: "Android WASM Clippy warnings-as-errors", re: /cargo\s+clippy\s+--manifest-path\s+apps\/android\/wasm\/Cargo\.toml[^\n]*-D\s+warnings/ },
      { label: "All-repo version parity check", re: /node\s+scripts\/bump-version\.mjs\s+--check\b/ },
      { label: "Core tests", re: /crossagents-core\b/ },
      { label: "API types tests", re: /crossagents-api-types\b/ },
      { label: "SQLite store tests", re: /crossagents-store-sqlite\b/ },
      { label: "Orchestrator tests", re: /crossagents-orchestrator\b/ },
      { label: "Drivers tests", re: /crossagents-drivers\b/ },
      { label: "Plugins tests", re: /crossagents-plugins\b/ },
      { label: "Link tests", re: /crossagents-link\b/ },
      { label: "CLI tests", re: /crossagents-cli\b/ },
      { label: "Hub tests", re: /cargo\s+test\s+-p\s+crossagents-hub\b/ },
      { label: "Mock-agent integration tests", re: /crossagents-mock-agent\b/ },
      { label: "WASM tests", re: /cargo\s+test\s+--manifest-path\s+apps\/android\/wasm\/Cargo\.toml\b/ },
      { label: "Android tests", re: /cargo\s+test\s+--manifest-path\s+apps\/android\/src-tauri\/Cargo\.toml\b/ },
      { label: "Desktop Tauri tests", re: /cargo\s+test\s+--manifest-path\s+apps\/gui\/src-tauri\/Cargo\.toml\b/ },
      { label: "Desktop native macOS (fast runner)/Windows CI", re: /macos-15-intel[\s\S]*windows-latest/ },
      { label: "GUI tests", re: /npm\s+--prefix\s+apps\/gui\s+test\b/ },
      { label: "Multi-host E2E tests", re: /npm\s+--prefix\s+apps\/gui\s+run\s+test:e2e\b/ },
      { label: "Real-Hub E2E tests", re: /npm\s+--prefix\s+apps\/gui\s+run\s+test:e2e:real-hub\b/ },
    ];
    for (const check of requiredChecks) {
      if (!check.re.test(ci)) {
        failures.push(`Baseline CI wiring: .github/workflows/ci.yml must run ${check.label}`);
      }
    }
    if (/\bmacos-latest\b/.test(ci)) {
      failures.push("Baseline CI wiring: .github/workflows/ci.yml must not use macos-latest (queue starvation); use macos-15-intel");
    }
  }

  return {
    failures,
    notes: [],
    summary: `contractTests=${presentTests}/${requiredTests.length}, ciWired=${failures.length === 0}`,
  };
}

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
