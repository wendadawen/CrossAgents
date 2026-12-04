import { existsSync, readFileSync } from "node:fs";
import { posix, resolve } from "node:path";
import {
  checkMapRatchet,
  checkScalarRatchet,
  isRustTestFile,
  rustProdCode,
  stripComments,
  walkFiles,
} from "./common.mjs";
import { extractImportSpecifiers, loadCrateGraph, tarjanScc } from "./graph.mjs";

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
    for (const f of walkFiles(root, `apps/${self}`, (p) =>
      /\.(?:ts|tsx|js|mjs)$/.test(p) && !/(?:^|\/)(?:dist|gen|binaries)\//.test(p),
    )) {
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

const PUB_DECL_RE = /^\s*pub\s+(?:async\s+)?(?:fn|struct|enum|trait|type|const|static)\b/gm;

export function checkHubPubLeaks(root, ratchet = {}) {
  const failures = [];
  const notes = [];
  const pubSummary = {};
  const includeModRs = ratchet.axis1?.hubPubLeaksIncludeModRs === true;
  for (const dom of ["api", "runtime", "accounts", "transport", "workspace", "plugins", "network"]) {
    const files = walkFiles(
      root,
      `crates/hub/src/${dom}`,
      (p) => p.endsWith(".rs") && (includeModRs || !p.endsWith("/mod.rs")) && !isRustTestFile(p),
    );
    let count = 0;
    for (const f of files) {
      const prod = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
      count += (prod.match(PUB_DECL_RE) || []).length;
    }
    pubSummary[dom] = count;
    checkScalarRatchet(failures, notes, `Hub '${dom}' bare pub leaks`, count, ratchet.axis1?.hubPubLeaks?.[dom] ?? 0);
  }
  return { ok: failures.length === 0, failures, notes, pubSummary };
}

/**
 * Counts bare `pub` items (outside tests) under one crate's `src/` and, when `max` is a number,
 * ratchets the count against it.
 */
export function checkCratePubLeaks(root, relDir, label, max) {
  const failures = [];
  const notes = [];
  const files = walkFiles(root, relDir, (p) => p.endsWith(".rs") && !isRustTestFile(p));
  let count = 0;
  for (const f of files) {
    const prod = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
    count += (prod.match(PUB_DECL_RE) || []).length;
  }
  if (typeof max === "number") {
    checkScalarRatchet(failures, notes, `${label} bare pub leaks`, count, max);
  }
  return { ok: failures.length === 0, failures, notes, count };
}

const PUB_LEAK_CRATES = [
  { key: "orchPubLeaks", relDir: "crates/orchestrator/src", label: "Orchestrator" },
  { key: "driversPubLeaks", relDir: "crates/drivers/src", label: "Drivers" },
  { key: "pluginsPubLeaks", relDir: "crates/plugins/src", label: "Plugins" },
];

function prodRustFiles(root, relDir) {
  return walkFiles(root, relDir, (p) => p.endsWith(".rs") && !isRustTestFile(p));
}

function prodRustSource(root, rel) {
  return stripComments(rustProdCode(readFileSync(resolve(root, rel), "utf8")), { rust: true });
}

/**
 * Hub transport is a lower layer than the HTTP API: it must not import `crate::api` nor build
 * its own `axum::Router` (routes are assembled by `api` only).
 */
export function checkHubTransportLayering(root) {
  const failures = [];
  const bannedUse = [
    { label: "imports crate::api", re: /\bcrate::api\b|\buse\s+crate::\{[^}]*\bapi\b/ },
    {
      label: "defines an axum::Router",
      re: /\baxum::Router\b|\bRouter::new\s*\(|\buse\s+axum::\{[^}]*\bRouter\b/,
    },
  ];
  for (const f of prodRustFiles(root, "crates/hub/src/transport")) {
    const prod = prodRustSource(root, f);
    for (const rule of bannedUse) {
      if (rule.re.test(prod)) failures.push(`Transport layering: ${f} ${rule.label}`);
    }
  }
  return { ok: failures.length === 0, failures };
}

/** `sqlx` and the raw pool are store-sqlite internals: nothing else in production may reach them. */
export function checkSqlxEncapsulation(root) {
  const failures = [];
  const banned = [
    { label: "crossagents_store_sqlite::sqlx", re: /\bcrossagents_store_sqlite::sqlx\b/ },
    { label: ".pool()", re: /\.pool\s*\(\s*\)/ },
  ];
  const files = [
    ...prodRustFiles(root, "crates").filter((f) => f.includes("/src/") && !f.startsWith("crates/store-sqlite/")),
    ...prodRustFiles(root, "apps/desktop/src-tauri/src"),
    ...prodRustFiles(root, "apps/mobile/src-tauri/src"),
  ];
  for (const f of files) {
    const prod = prodRustSource(root, f);
    for (const rule of banned) {
      if (rule.re.test(prod)) failures.push(`Store encapsulation: ${f} must not use ${rule.label} outside crates/store-sqlite`);
    }
  }
  return { ok: failures.length === 0, failures };
}

export function checkGuiLayerEdges(guiGraph, ratchet = {}) {
  const failures = [];
  const notes = [];
  const prodFiles = guiGraph.allTsFiles.filter((f) => !/\.test\.tsx?$/.test(f));
  const prodSet = new Set(prodFiles);
  const uiToShell = [];
  const featuresToViews = [];

  for (const f of prodFiles) {
    for (const target of guiGraph.adj.get(f) || []) {
      if (!prodSet.has(target)) continue;
      if (f.startsWith("apps/gui/src/ui/") && target.startsWith("apps/gui/src/shell/")) {
        uiToShell.push(`${f} -> ${target}`);
      }
      if (f.startsWith("apps/gui/src/features/") && target.startsWith("apps/gui/src/views/")) {
        featuresToViews.push(`${f} -> ${target}`);
      }
    }
  }

  if (ratchet.axis1?.forbidUiToShell === true) {
    for (const edge of uiToShell) {
      failures.push(`Layer boundary: ui/ must not import shell/ (${edge})`);
    }
  }
  if (typeof ratchet.axis1?.maxFeaturesToViews === "number") {
    checkScalarRatchet(
      failures,
      notes,
      "GUI features/ -> views/ edges",
      featuresToViews.length,
      ratchet.axis1.maxFeaturesToViews,
    );
  }

  return {
    ok: failures.length === 0,
    failures,
    notes,
    uiToShellCount: uiToShell.length,
    featuresToViewsCount: featuresToViews.length,
    uiToShell,
    featuresToViews,
  };
}

export function checkAxis1(root, ratchet, guiGraph, requireCargo) {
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
    { name: "features/team", prefix: "apps/gui/src/features/team/", allowed: new Set(["apps/gui/src/features/team/index.ts"]) },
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

  // 1e. Rust pub(super) Encapsulation check across ALL 7 crates/hub/src/ domain subdirectories + orchestrator
  const hubPub = checkHubPubLeaks(root, ratchet);
  failures.push(...hubPub.failures);
  notes.push(...hubPub.notes);
  const pubSummary = hubPub.pubSummary;
  const cratePub = {};
  for (const { key, relDir, label } of PUB_LEAK_CRATES) {
    const res = checkCratePubLeaks(root, relDir, label, ratchet.axis1?.[key]);
    failures.push(...res.failures);
    notes.push(...res.notes);
    cratePub[key] = res.count;
  }

  // 1e'. Layer guards: hub transport below api, sqlx/pool sealed inside store-sqlite
  for (const res of [checkHubTransportLayering(root), checkSqlxEncapsulation(root)]) {
    failures.push(...res.failures);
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

  // 1g. GUI Layer Edges: ui/ -> shell/ and features/ -> views/
  const guiLayers = checkGuiLayerEdges(guiGraph, ratchet);
  failures.push(...guiLayers.failures);
  notes.push(...guiLayers.notes);

  return {
    failures,
    notes,
    summary: `crates=${graph.size} (${source}), tsCycles=${sccs.length}, multiPlatformViolations=${multiPlatformViolations}, uiToShell=${guiLayers.uiToShellCount}, featuresToViews=${guiLayers.featuresToViewsCount}, pubLeaks=${JSON.stringify(pubSummary)}, cratePubLeaks=${JSON.stringify(cratePub)}, fanOut>${maxFanOut}=${Object.keys(fanOutOver).length}, featFanIn>${maxFeatureFanIn}=${Object.keys(featureFanInOver).length}`,
  };
}
