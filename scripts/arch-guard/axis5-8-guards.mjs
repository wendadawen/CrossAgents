import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { posix, resolve } from "node:path";
import {
  DEFAULT_ROOT,
  checkScalarRatchet,
  isRustTestFile,
  rustProdCode,
  stripComments,
  walkFiles,
} from "./common.mjs";

export function checkAxis5(root, ratchet) {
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

/**
 * Axis 6d: Detects banned legacy subordinate-node/hub copy (`中心`, `远端执行节点`) in
 * comment-stripped production TS/TSX or Rust source.
 */
/**
 * User-visible product copy must say Hub, not the retired name 主机.
 * Physical machines stay 机器/设备.
 */
const HUB_PRODUCT_COPY_DIRS = [
  "apps/gui/src/app",
  "apps/gui/src/dev",
  "apps/gui/src/features/connection",
  "apps/gui/src/features/conversation-list",
  "apps/gui/src/features/files",
  "apps/gui/src/features/home",
  "apps/gui/src/features/hosts",
  "apps/gui/src/remote",
  "apps/gui/src/views/services",
  "apps/desktop/src-tauri/src",
  "apps/mobile/android-src",
  "apps/mobile/src-tauri/src",
  "crates/link-wasm/src",
];

const HUB_PRODUCT_COPY_FILES = [
  "apps/gui/src/lib/connection.ts",
  "apps/gui/src/lib/hosts.ts",
  "apps/gui/src/lib/link.ts",
  "apps/gui/src/ui/PairingCodeForm.tsx",
  "apps/gui/src/views/Devices.tsx",
  "apps/gui/src/views/DeviceRow.tsx",
  "apps/gui/src/views/useDevicesData.ts",
  "apps/gui/src/views/Quota.tsx",
  "apps/gui/src/views/Services.tsx",
  "apps/gui/src/views/Settings.tsx",
  "crates/hub/src/api/system.rs",
  "crates/hub/src/transport/link.rs",
];

export function checkHubProductCopy(src, file = "<input>", { isRust = false, isKt = false } = {}) {
  const prod = isRust ? rustProdCode(src) : src;
  const clean = stripComments(prod, { backticks: !isRust && !isKt, rust: isRust });
  const violations = [];
  const bannedRe = /主机/g;
  let m;
  while ((m = bannedRe.exec(clean)) !== null) {
    const line = clean.slice(0, m.index).split("\n").length;
    violations.push(`Legacy product copy '主机' in ${file}:${line}`);
  }
  return violations;
}

export function scanHubProductCopy(root) {
  const failures = [];
  const consider = (rel, src, kind) => {
    if (/\.test\.tsx?$/.test(rel) || isRustTestFile(rel)) return;
    failures.push(...checkHubProductCopy(src, rel, kind));
  };
  for (const dir of HUB_PRODUCT_COPY_DIRS) {
    const ext = dir.endsWith("android-src") ? ".kt" : dir.includes("src-tauri") || dir === "crates/link-wasm/src" ? ".rs" : ".ts";
    const pred = (p) => (ext === ".ts" ? /\.tsx?$/.test(p) : p.endsWith(ext));
    for (const rel of walkFiles(root, dir, pred)) {
      consider(rel, readFileSync(resolve(root, rel), "utf8"), { isRust: ext === ".rs", isKt: ext === ".kt" });
    }
  }
  for (const rel of HUB_PRODUCT_COPY_FILES) {
    const abs = resolve(root, rel);
    if (!existsSync(abs)) continue;
    consider(rel, readFileSync(abs, "utf8"), { isRust: rel.endsWith(".rs") });
  }
  return failures;
}

export function checkLegacyTerminology(src, file = "<input>", { isRust = false, isKt = false, isMarkdown = false } = {}) {
  const prod = isRust ? rustProdCode(src) : src;
  const clean = isMarkdown
    ? prod.replace(/<!--[\s\S]*?-->/g, "")
    : stripComments(prod, { backticks: !isRust && !isKt, rust: isRust });
  const violations = [];
  const bannedRe = /中心|远端执行节点/g;
  let m;
  while ((m = bannedRe.exec(clean)) !== null) {
    const line = clean.slice(0, m.index).split("\n").length;
    violations.push(`Legacy terminology '${m[0]}' in ${file}:${line}`);
  }
  return violations;
}

export function checkAxis6(root, guiGraph, ratchet) {
  const failures = [];
  const cfg =
    ratchet ??
    (existsSync(resolve(root, "scripts/arch-ratchet.json"))
      ? JSON.parse(readFileSync(resolve(root, "scripts/arch-ratchet.json"), "utf8"))
      : {});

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
    ...walkFiles(root, "apps/desktop/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
    ...walkFiles(root, "apps/mobile/src-tauri/src", (p) => p.endsWith(".rs") && !isRustTestFile(p)),
  ];
  for (const f of prodRustFiles) {
    const src = readFileSync(resolve(root, f), "utf8");
    if (!/中心|远端执行节点/.test(src)) continue;
    const hits = checkLegacyTerminology(src, f, { isRust: true });
    legacyTermHits += hits.length;
    failures.push(...hits);
  }

  if (cfg.axis6?.scanKtAndDocs === true) {
    for (const f of walkFiles(root, "apps/mobile/android-src", (p) => p.endsWith(".kt"))) {
      const src = readFileSync(resolve(root, f), "utf8");
      if (!/中心|远端执行节点/.test(src)) continue;
      const hits = checkLegacyTerminology(src, f, { isKt: true });
      legacyTermHits += hits.length;
      failures.push(...hits);
    }
    for (const f of walkFiles(root, "docs", (p) => p.endsWith(".md"))) {
      const src = readFileSync(resolve(root, f), "utf8");
      if (!/中心|远端执行节点/.test(src)) continue;
      const hits = checkLegacyTerminology(src, f, { isMarkdown: true });
      legacyTermHits += hits.length;
      failures.push(...hits);
    }
  }

  const hubProductHits = scanHubProductCopy(root);
  failures.push(...hubProductHits);

  return {
    failures,
    notes: [],
    summary: `no phone/mobile.css, strict CSP, no AppShell will-change: transform, legacyTerms=${legacyTermHits}, hubProductCopy=${hubProductHits.length}`,
  };
}

export function checkAxis7(root, ratchet) {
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

export function checkCiWorkflows(root = DEFAULT_ROOT) {
  const failures = [];

  // 8c. .github/workflows/ci.yml must run full-crate Rust, Android, Desktop Tauri, WASM, GUI, E2E & Real-Hub E2E tests
  const ciPath = resolve(root, ".github/workflows/ci.yml");
  if (!existsSync(ciPath)) {
    failures.push("Baseline CI wiring: missing .github/workflows/ci.yml");
  } else {
    const ci = readFileSync(ciPath, "utf8").replace(/^\s*#.*$/gm, "");
    const requiredChecks = [
      { label: "Workspace Clippy --all-targets warnings-as-errors", re: /cargo\s+clippy\s+--workspace\s+--all-targets[^\n]*-D\s+warnings/ },
      { label: "Desktop Tauri Clippy warnings-as-errors", re: /cargo\s+clippy\s+--manifest-path\s+apps\/desktop\/src-tauri\/Cargo\.toml[^\n]*-D\s+warnings/ },
      { label: "Android Tauri Clippy warnings-as-errors", re: /cargo\s+clippy\s+--manifest-path\s+apps\/mobile\/src-tauri\/Cargo\.toml[^\n]*-D\s+warnings/ },
      { label: "Link WASM Clippy warnings-as-errors", re: /cargo\s+clippy\s+--manifest-path\s+crates\/link-wasm\/Cargo\.toml[^\n]*-D\s+warnings/ },
      { label: "All-repo version parity check", re: /node\s+scripts\/bump-version\.mjs\s+--check\b/ },
      { label: "Core tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-core\b/ },
      { label: "API types tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-api-types\b/ },
      { label: "SQLite store tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-store-sqlite\b/ },
      { label: "Orchestrator tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-orchestrator\b/ },
      { label: "Drivers tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-drivers\b/ },
      { label: "Plugins tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-plugins\b/ },
      { label: "Link tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-link\b/ },
      { label: "CLI tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-cli\b/ },
      { label: "Hub tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-hub\b/ },
      { label: "Mock-agent integration tests", re: /cargo\s+test\s+(?:[^\n]*\s)?-p\s+crossagents-mock-agent\b/ },
      { label: "Session-domain guard tests", re: /node\s+--test[^\n]*\bscripts\/session-domain-guard\.test\.mjs\b/ },
      { label: "WASM tests", re: /cargo\s+test\s+--manifest-path\s+crates\/link-wasm\/Cargo\.toml\b/ },
      { label: "Android tests", re: /cargo\s+test\s+--manifest-path\s+apps\/mobile\/src-tauri\/Cargo\.toml\b/ },
      { label: "Desktop Tauri tests", re: /cargo\s+test\s+--manifest-path\s+apps\/desktop\/src-tauri\/Cargo\.toml\b/ },
      { label: "Desktop native macOS (fast runner)/Windows CI", re: /macos-15-intel[\s\S]*windows-latest/ },
      { label: "Desktop frontend build", re: /npm\s+--prefix\s+apps\/desktop\s+run\s+build:frontend\b/ },
      { label: "Android frontend build", re: /npm\s+--prefix\s+apps\/mobile\s+run\s+build\b/ },
      { label: "Web/PWA frontend build", re: /npm\s+--prefix\s+apps\/web\s+run\s+build\b/ },
      { label: "GUI tests", re: /npm\s+--prefix\s+apps\/gui\s+test\b/ },
      { label: "Multi-host E2E tests", re: /npm\s+--prefix\s+apps\/gui\s+run\s+test:e2e\b/ },
      { label: "Real-Hub E2E tests", re: /npm\s+--prefix\s+apps\/gui\s+run\s+test:e2e:real-hub\b/ },
      {
        label: "Clean ts-rs bindings regeneration check",
        re: /rm\s+-rf\s+packages\/protocol\/bindings\/\*[\s\S]*cargo\s+test\s+-p\s+crossagents-api-types[\s\S]*git\s+(?:diff\s+--exit-code|status\s+--porcelain)\s+packages\/protocol\/bindings\//,
      },
    ];
    for (const check of requiredChecks) {
      if (!check.re.test(ci)) {
        failures.push(`Baseline CI wiring: .github/workflows/ci.yml must run ${check.label}`);
      }
    }
    const native = ci.split("\n  tauri-desktop-native:\n")[1]?.split(/\n  [\w-]+:\n/)[0] ?? "";
    for (const check of [
      { label: "Cursor ACP tests", re: /^ +cargo test -p crossagents-drivers --lib --locked cursor_native::tests::acp:: *$/m },
      { label: "session identity migration tests", re: /^ +cargo test -p crossagents-store-sqlite --lib --locked session_domain_migration_preserves_identity_and_rejects_conversion *$/m },
      { label: "real collaboration process tests", re: /^ +cargo test -p crossagents-mock-agent --test work_start --locked *$/m },
    ]) {
      if (!check.re.test(native)) {
        failures.push(`Baseline CI wiring: native desktop matrix must run ${check.label}`);
      }
    }
  }

  // Scan ALL .github/workflows/*.yml files to ban macos-latest (queue starvation)
  const workflowsDir = resolve(root, ".github/workflows");
  if (existsSync(workflowsDir)) {
    const workflowFiles = readdirSync(workflowsDir)
      .filter((name) => /\.ya?ml$/i.test(name))
      .sort();
    for (const name of workflowFiles) {
      const content = readFileSync(resolve(workflowsDir, name), "utf8");
      if (/\bmacos-latest\b/.test(content)) {
        failures.push(
          `Baseline CI wiring: .github/workflows/${name} must not use macos-latest (queue starvation); use macos-15-intel`,
        );
      }
    }
  }

  // 8d. .github/workflows/mobile-pwa.yml WASM cache key must hash all crates/link/src/** + Cargo.lock
  const pwaPath = resolve(root, ".github/workflows/mobile-pwa.yml");
  if (!existsSync(pwaPath)) {
    failures.push("Baseline CI wiring: missing .github/workflows/mobile-pwa.yml");
  } else {
    const pwa = readFileSync(pwaPath, "utf8");
    const keyLine = pwa.match(/key:\s*\$\{\{[^\n]*hashFiles\(([^)]+)\)/)?.[1] ?? "";
    if (!keyLine.includes("crates/link-wasm/**")) {
      failures.push("Baseline CI wiring: .github/workflows/mobile-pwa.yml WASM cache hashFiles(...) must include 'crates/link-wasm/**'");
    }
    if (!keyLine.includes("crates/link/src/**")) {
      failures.push("Baseline CI wiring: .github/workflows/mobile-pwa.yml WASM cache hashFiles(...) must include 'crates/link/src/**'");
    }
    if (!keyLine.includes("Cargo.lock")) {
      failures.push("Baseline CI wiring: .github/workflows/mobile-pwa.yml WASM cache hashFiles(...) must include 'Cargo.lock'");
    }
  }

  return { ok: failures.length === 0, failures };
}

export function checkHostLayout(root = DEFAULT_ROOT) {
  const failures = [];
  const required = [
    "apps/desktop/package.json",
    "apps/desktop/src/host.ts",
    "apps/desktop/src-tauri/Cargo.toml",
    "apps/desktop/src-tauri/tauri.conf.json",
    "apps/desktop/scripts/tauri-bundle.mjs",
    "apps/mobile/package.json",
    "apps/mobile/src/host.ts",
    "apps/mobile/src-tauri/Cargo.toml",
    "apps/mobile/src-tauri/tauri.conf.json",
    "apps/mobile/android-src/KeepAliveService.kt",
    "apps/mobile/scripts/patch-android-manifest.mjs",
    "apps/web/package.json",
    "apps/web/src/host.ts",
    "apps/web/scripts/split-wasm.mjs",
    "apps/gui/src/platform/host.ts",
    "crates/link-wasm/Cargo.toml",
    "crates/link-wasm/.cargo/config.toml",
    "packages/link-wasm/package.json",
    "packages/link-wasm/wasm-pkg.d.ts",
    "packages/link-wasm/.gitignore",
  ];
  for (const rel of required) {
    if (!existsSync(resolve(root, rel))) failures.push(`Host layout: missing '${rel}'`);
  }
  for (const rel of ["apps/android", "apps/gui/src-tauri", "apps/gui/src/remote/wasm-pkg"]) {
    if (existsSync(resolve(root, rel))) failures.push(`Host layout: obsolete path '${rel}' must be removed`);
  }
  return { ok: failures.length === 0, failures };
}

export function checkAxis8(root = DEFAULT_ROOT) {
  const failures = [];

  // 8a. Critical contract test files must exist
  const requiredTests = [
    "crates/hub/tests/hub_purify.rs",
    "apps/desktop/src-tauri/src/remote/tests.rs",
    "apps/mobile/src-tauri/src/pool.rs",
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

  failures.push(...checkHostLayout(root).failures, ...checkCiWorkflows(root).failures);

  return {
    failures,
    notes: [],
    summary: `contractTests=${presentTests}/${requiredTests.length}, ciWired=${failures.length === 0}`,
  };
}
