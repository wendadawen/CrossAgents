import { existsSync, readFileSync } from "node:fs";
import { posix, resolve } from "node:path";
import {
  DEFAULT_ROOT,
  checkScalarRatchet,
  findMatchingDelim,
  isRustTestFile,
  rustProdCode,
  splitTopLevel,
  stripComments,
  walkFiles,
} from "./common.mjs";
import { extractImportSpecifiers } from "./graph.mjs";
import { checkTauriIpcContracts } from "./axis3-ipc.mjs";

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
    { label: "deleted device enum DeviceKind", re: /\bDeviceKind\b/ },
    { label: "deleted mutable-name lookup AgentKey", re: /\bAgentKey\b/ },
    { label: "deleted mutable-name store helper get_agent_by_name", re: /\bget_agent_by_name\b/ },
    { label: "renamed event kind EventKind::NodeChanged (now HubChanged)", re: /\bNodeChanged\b/ },
    { label: "renamed wire event \"node.changed\" (now \"hub.changed\")", re: /["'`]node\.changed["'`]/ },
    { label: "deleted Run::in_place field", re: /\bRun::in_place\b|\.in_place\b|\bin_place\s*:/ },
    { label: "deleted Device::revoked_at field", re: /\bDevice::revoked_at\b|\.revoked_at\b|\brevoked_at\s*:/ },
  ];

  const prodRust = [
    ...walkFiles(root, "apps/gui/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "crates", (p) => p.includes("/src/") && p.endsWith(".rs") && !isRustTestFile(p)),
  ];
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

const HUB_API_JSON_VALUE_ALLOWLIST = new Set(["crates/hub/src/api/system.rs"]);

/**
 * Axis 3h: wire payloads are typed. No `Json<serde_json::Value>` in hub API handlers (except the
 * generic tool-call passthrough in `api/system.rs`) and no `serde_json::Value` in the link wire
 * protocol (`crates/link/src/proto.rs`).
 */
export function checkWireTyping(root = DEFAULT_ROOT) {
  const failures = [];
  const apiJsonValue = /\bJson\s*<\s*(?:serde_json::)?Value\s*>/;
  for (const f of walkFiles(root, "crates/hub/src/api", (p) => p.endsWith(".rs") && !isRustTestFile(p))) {
    if (HUB_API_JSON_VALUE_ALLOWLIST.has(f)) continue;
    const prod = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
    if (apiJsonValue.test(prod)) {
      failures.push(`Typed boundary: ${f} must not use Json<serde_json::Value> (use a typed DTO)`);
    }
  }
  const protoRel = "crates/link/src/proto.rs";
  const protoAbs = resolve(root, protoRel);
  if (existsSync(protoAbs)) {
    const prod = stripComments(rustProdCode(readFileSync(protoAbs, "utf8")), { rust: true });
    if (/\bserde_json::Value\b|\buse\s+serde_json::\{[^}]*\bValue\b/.test(prod)) {
      failures.push(`Typed boundary: ${protoRel} must not use serde_json::Value on the wire protocol`);
    }
  }
  return { ok: failures.length === 0, failures };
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

function stripRustStringLiterals(src) {
  let out = "";
  let i = 0;
  while (i < src.length) {
    const ch = src[i];
    const next = src[i + 1];
    if (ch === "r" && (next === '"' || next === "#")) {
      let j = i + 1;
      while (j < src.length && src[j] === "#") j++;
      if (src[j] === '"') {
        const endSeq = `"${"#".repeat(j - (i + 1))}`;
        const endIdx = src.indexOf(endSeq, j + 1);
        if (endIdx !== -1) {
          out += src.slice(i, endIdx + endSeq.length).replace(/[^\n]/g, " ");
          i = endIdx + endSeq.length;
          continue;
        }
      }
    }
    if (ch === '"') {
      const start = i++;
      while (i < src.length) {
        if (src[i] === "\\" && i + 1 < src.length) {
          i += 2;
          continue;
        }
        i++;
        if (src[i - 1] === '"') break;
      }
      out += src.slice(start, i).replace(/[^\n]/g, " ");
      continue;
    }
    out += src[i++];
  }
  return out;
}

/**
 * Axis 3g: Detects duplicate Rust imports inside `use ...::{...};` trees (e.g. `use foo::{A, B, A};`).
 */
export function checkDuplicateRustImports(root = DEFAULT_ROOT) {
  const failures = [];
  const rustFiles = [
    ...walkFiles(root, "crates", (p) => p.endsWith(".rs")),
    ...walkFiles(root, "apps/gui/src-tauri/src", (p) => p.endsWith(".rs")),
    ...walkFiles(root, "apps/android/src-tauri/src", (p) => p.endsWith(".rs")),
    ...walkFiles(root, "apps/android/wasm/src", (p) => p.endsWith(".rs")),
  ];

  for (const f of rustFiles) {
    const raw = readFileSync(resolve(root, f), "utf8");
    const clean = stripRustStringLiterals(stripComments(raw, { rust: true }));
    const useRe = /(?:^|[\s{};])(?:pub(?:\s*\([^)]*\))?\s+)?use\s+([^;]+);/g;
    let m;
    while ((m = useRe.exec(clean)) !== null) {
      const stmt = m[1];
      if (!stmt.includes("{")) continue;
      const line = clean.slice(0, m.index).split("\n").length;
      const seenPaths = new Set();
      const seenBindings = new Set();
      const visitTree = (expr, prefix) => {
        for (const rawEntry of splitTopLevel(expr, ",", { rust: true })) {
          const trimmed = rawEntry.trim();
          if (!trimmed || /#\[\s*cfg\s*\(/.test(trimmed)) continue;
          const entry = trimmed.replace(/^(?:#\[[^\]]*\]\s*)+/, "").trim();
          if (!entry) continue;
          const braceIdx = entry.indexOf("{");
          if (braceIdx !== -1 && entry.endsWith("}")) {
            const subPrefix = entry.slice(0, braceIdx).replace(/\s+/g, "");
            visitTree(entry.slice(braceIdx + 1, -1), `${prefix}${subPrefix}`);
            continue;
          }
          const norm = entry.replace(/\s+/g, " ").trim();
          const asMatch = norm.match(/^(.+?)\s+as\s+([A-Za-z0-9_]+)$/);
          const pathPart = (asMatch ? asMatch[1] : norm).replace(/\s+/g, "");
          const fullPath = `${prefix}${pathPart}`;
          const binding = asMatch
            ? asMatch[2]
            : pathPart === "self"
              ? prefix.replace(/::$/, "").split("::").pop() || "self"
              : pathPart.split("::").pop();
          if (seenPaths.has(fullPath) || (binding && binding !== "*" && binding !== "_" && seenBindings.has(binding))) {
            failures.push(`Duplicate Rust import '${fullPath}' in ${f}:${line}`);
          } else {
            seenPaths.add(fullPath);
            if (binding && binding !== "*" && binding !== "_") seenBindings.add(binding);
          }
        }
      };
      visitTree(stmt, "");
    }
  }

  return { ok: failures.length === 0, failures };
}

export const TS_ANY_RE = /:\s*any\b|\bas\s+any\b|<any>|Array<any>|\bany\[\]/g;

export function countTsAnyEscapeHatches(cleanSrc) {
  return (cleanSrc.match(TS_ANY_RE) || []).length;
}

/**
 * Checks all `#[tauri::command]` signatures across Desktop (`apps/gui/src-tauri/src/`) and
 * Android (`apps/android/src-tauri/src/`) for raw `serde_json::Value` / `Value` usage.
 */
export function checkTauriRawJsonCommands(root = DEFAULT_ROOT, ratchet = {}) {
  const failures = [];
  const hits = [];
  const files = [
    ...walkFiles(root, "apps/gui/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "apps/android/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
  ];

  for (const f of files) {
    const clean = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });
    const cmdAttrRe = /#\[tauri::command(?:\([^)]*\))?\]/g;
    let am;
    while ((am = cmdAttrRe.exec(clean)) !== null) {
      let pos = am.index + am[0].length;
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
      const braceIdx = clean.indexOf("{", closeParen);
      if (braceIdx === -1) continue;
      const sig = clean.slice(pos, braceIdx);
      if (/\b(?:serde_json::)?Value\b/.test(sig)) {
        hits.push({ file: f, fnName });
        if (ratchet.axis3?.forbidAllTauriRawJson === true) {
          failures.push(`Typed boundary: #[tauri::command] '${fnName}' in ${f} must not use raw serde_json::Value`);
        }
      }
    }
  }

  return { ok: failures.length === 0, failures, count: hits.length, hits };
}

export function checkAxis3(root, ratchet, guiGraph) {
  const failures = [];
  const notes = [];

  const apiVer = checkApiVersionParity(root);
  failures.push(...apiVer.failures);

  // 3a. API Route Parity & Deleted Artifact / Endpoint Resurrection Guards
  const deletedArtifacts = [
    "crates/hub/src/transport/webrtc.rs",
    "crates/hub/src/workspace/prices.rs",
    "apps/gui/src/lib/inputMode.ts",
    "apps/gui/src/styles.css",
    "apps/gui/src/shell/shell.css",
    "apps/gui/src/views/useRailResize.ts",
    "apps/gui/scripts/browser-regression.mjs",
    "apps/gui/scripts/hub-integration.tsx",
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
    "apps/gui/src/menubar.tsx",
    "apps/gui/src/menu.tsx",
    "apps/gui/src/ui/MoreMenu.tsx",
    "apps/gui/src/app/freshStart.ts",
    "packages/protocol/bindings/AgentProfile.ts",
    "packages/protocol/bindings/DeviceKind.ts",
    "packages/protocol/bindings/Role.ts",
    "packages/protocol/bindings/ModelSwitch.ts",
    "packages/ui",
  ];
  for (const df of deletedArtifacts) {
    if (existsSync(resolve(root, df))) {
      failures.push(`Deleted artifact guard: removed file '${df}' must not return`);
    }
  }

  // Single-implementation UI primitive guard: Avatar must only be defined in ui/Avatar.tsx.
  for (const f of guiGraph.allTsFiles) {
    if (f === "apps/gui/src/ui/Avatar.tsx" || /\.test\.tsx?$/.test(f)) continue;
    const clean = stripComments(readFileSync(resolve(root, f), "utf8"), { backticks: true });
    if (/\bexport\s+function\s+Avatar\b/.test(clean)) {
      failures.push(`Single-implementation guard: duplicate Avatar component exported in '${f}' (must use ui/Avatar.tsx)`);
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
    hatches.any += countTsAnyEscapeHatches(clean);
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

  const tauriRawJson = checkTauriRawJsonCommands(root, ratchet);
  failures.push(...tauriRawJson.failures);
  if (ratchet.axis3?.forbidAllTauriRawJson !== true && tauriRawJson.count > 0) {
    notes.push(`Tauri raw serde_json::Value commands: ${tauriRawJson.count}`);
  }

  // 3f. Zero Legacy Compatibility Shims (v1 migrations, 3-endpoint fallbacks, single-remote commands/fields)
  const legacyCompat = checkLegacyCompat(root);
  failures.push(...legacyCompat.failures);

  // 3h. Typed wire boundaries (hub API handlers, link protocol)
  const wireTyping = checkWireTyping(root);
  failures.push(...wireTyping.failures);

  // 3g. Duplicate Rust Import Detector
  const dupImports = checkDuplicateRustImports(root);
  failures.push(...dupImports.failures);

  return {
    failures,
    notes,
    summary: `hubRoutes=${routeParity.hubRouteCount}, apiCalls=${routeParity.checkedCalls}, ipcCalls=${ipc.checkedCalls}, remoteRawJson=${rawJsonValueHits}, tauriRawJson=${tauriRawJson.count}, legacyCompat=${legacyCompat.failures.length}, wireTyping=${wireTyping.failures.length}, dupRustImports=${dupImports.failures.length}, hatches=${JSON.stringify(hatches)}, orphans=${orphans.length}, cssOrphans=${cssOrphans.length}`,
  };
}
