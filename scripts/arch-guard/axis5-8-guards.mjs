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

// The exact libtest selectors must still name test declarations: Cargo can exit
// successfully with zero matching tests when an exact selector becomes stale.
const nativeHostCases = [
  ["crates/drivers/src/host/wire.rs", "host::wire::tests::frames_round_trip"],
  ["crates/drivers/src/host/client.rs", "host::client::tests::storage_failure_never_acknowledges_a_source_frame"],
  ["crates/drivers/src/host/serve/tests.rs", "host::serve::tests::replays_what_was_not_acknowledged"],
  ["crates/drivers/src/host/serve/tests.rs", "host::serve::tests::retained_window_reports_evicted_unacknowledged_frames"],
];

const nativeExecutionCases = [
  ["crates/mock-agent/tests/mcp_execution_evidence.rs", "one_mutation_one_durable_receipt_across_rpc_and_http_replay_and_restart"],
  ["crates/mock-agent/tests/mcp_execution_evidence.rs", "killing_stdio_caller_does_not_cancel_a_detached_browser_result"],
  ["crates/mock-agent/tests/landing.rs", "merged_tasks_with_a_reverted_net_diff_have_no_pending_delivery"],
  ["crates/mock-agent/tests/landing.rs", "failed_round_with_work_has_a_durable_pending_clock_and_can_land"],
  ["crates/mock-agent/tests/landing.rs", "checks_on_an_old_sha_do_not_fail_or_verify_new_round_content"],
  ["crates/mock-agent/tests/landing.rs", "plan_pending_clock_is_from_submission_and_survives_restart_and_metadata"],
  ["crates/mock-agent/tests/landing.rs", "successful_checks_are_bound_to_their_input_sha_not_the_later_merge"],
  ["crates/orchestrator/src/tests_verification/tests_finish.rs", "tests_verification::tests_finish::round_outcomes_keep_delivery_task_and_check_states_distinct"],
  ["crates/orchestrator/src/tests_verification/tests_finish.rs", "tests_verification::tests_finish::explicit_wait_survives_idle_and_clock_ticks_until_resumed"],
  ["crates/orchestrator/src/tests_verification/tests_finish.rs", "tests_verification::tests_finish::an_open_pr_receipt_is_not_a_local_merge_or_a_current_verified_version"],
  ["crates/store-sqlite/src/tests/notices.rs", "tests::notices::approval_receipt_is_single_settlement_with_independent_delivery"],
  ["crates/store-sqlite/src/tests/host_receipts.rs", "tests::host_receipts::sqlite_receipts_are_contiguous_durable_and_scoped_to_a_physical_epoch"],
  ["crates/drivers/tests/host_receipt_process.rs", "real_host_does_not_ack_a_failed_sqlite_receipt"],
  ["crates/hub/tests/api/work_admission.rs", "work_admission::staged_team_session_is_not_another_kind_of_solo_chat"],
];

const nativeExecutionModules = [
  ["crates/orchestrator/src/lib.rs", "tests_verification"],
  ["crates/orchestrator/src/tests_verification/mod.rs", "tests_finish"],
  ["crates/store-sqlite/src/lib.rs", "tests"],
  ["crates/store-sqlite/src/tests/mod.rs", "notices"],
  ["crates/store-sqlite/src/tests/mod.rs", "host_receipts"],
  ["crates/hub/tests/api.rs", "work_admission"],
];

const directProtocolCases = [
  ...["prompt_selects_model_and_mode_and_streams_output", "unknown_model_is_a_warning", "permissions_follow_policy",
    "interrupt_stops_a_running_turn", "crash_is_reported", "shutdown_is_not_reported_as_exit", "optional_operations_are_unsupported"]
    .map(name => ["crates/drivers/tests/acp_process.rs", name]),
  ...["opens_a_thread_streams_and_reports_turns", "sessions_share_one_process_per_account", "interrupt_cancels_the_running_turn",
    "steering_into_a_running_turn", "permission_requests_follow_policy_or_handler", "suspended_session_resumes_in_a_new_process",
    "fork_and_rollback", "model_effort_and_diffs", "speed_is_sent_as_service_tier_only_when_picked", "failed_turns_and_crashes_are_reported"]
    .map(name => ["crates/drivers/tests/codex_process.rs", name]),
];

// CI uses explicit jobs and steps so the dependency and failure rules can be checked
// without loading a third-party YAML parser before npm dependencies are installed.
function checkRequiredCiLanes(ci) {
  const failures = [];
  const fail = message => failures.push(`Baseline CI wiring: ${message}`);
  const jobs = new Map();
  const jobSource = ci.split(/^jobs:\s*$/m)[1] ?? "";
  for (const match of jobSource.matchAll(/^  ([\w-]+):\n([\s\S]*?)(?=^  [\w-]+:\n|$(?![\s\S]))/gm)) {
    const [header, ...steps] = match[2].split(/^      - /m);
    jobs.set(match[1], { header, steps });
  }
  const timeouts = {
    guard: 30, rust: 30, wasm: 30, "tauri-desktop": 30, "tauri-desktop-native": 30,
    gui: 25, browser: 25, bundles: 25, "multi-host-e2e": 25, "real-hub-e2e": 25, "ci-gate": 5,
  };
  const jobNames = Object.keys(timeouts);
  const requiredJobs = jobNames.filter(name => name !== "ci-gate");
  const independent = "${{ !cancelled() }}";
  const after = id => `\${{ !cancelled() && steps.${id}.outcome == 'success' }}`;
  const lines = section => (section ?? "").split("\n").map(line => line.trim());
  const exact = (section, line) => lines(section).includes(line);
  const byId = (job, id) => jobs.get(job)?.steps.find(step => exact(step, `id: ${id}`));
  const stepRun = step => step?.split(/^ {8}run: /m)[1]?.split(/^ {8}\S/m)[0].trim();
  const commandStep = (job, cmd) => jobs.get(job)?.steps.find(step => {
    // Every native gate has its own single-command script and failure result.
    if (job === "tauri-desktop-native") return [cmd, `|\n          ${cmd}`].includes(stepRun(step));
    return exact(step, `run: ${cmd}`) || (exact(step, "run: |") && exact(step, cmd));
  });
  const requiredSteps = new Map();
  const requireStep = (job, cmd, condition = independent, label = cmd) => {
    const step = commandStep(job, cmd);
    const used = requiredSteps.get(job) ?? new Set();
    if (!step || used.has(step) || (condition && !exact(step, `if: ${condition}`)) ||
        (job === "tauri-desktop-native" && !exact(step, "shell: bash"))) {
      fail(`${job} must run ${label} independently with its required prerequisites`);
    }
    used.add(step);
    requiredSteps.set(job, used);
    return step;
  };
  const requireLines = (section, required, label) => {
    for (const line of required) {
      if (!exact(section, line)) fail(`${label} missing ${line}`);
    }
  };

  const requireNpmInstall = job => {
    const install = byId(job, "npm");
    requireLines(install, ["run: npm --prefix apps/gui ci"], `${job} dependencies`);
    if (/^\s*if:/m.test(install ?? "")) fail(`${job} dependencies must not be conditionally skipped`);
  };

  if (jobs.size !== jobNames.length || jobNames.some(job => !jobs.has(job))) {
    fail("all required jobs and CI gate must be declared");
  }
  if (/^\s*continue-on-error:/m.test(ci)) fail("required jobs and steps must propagate failure");
  for (const [job, timeout] of Object.entries(timeouts)) {
    const header = jobs.get(job)?.header;
    requireLines(header, [`timeout-minutes: ${timeout}`], job);
    if (job === "multi-host-e2e" || job === "real-hub-e2e") {
      requireLines(header, ["needs: bundles", `if: ${independent}`], job);
    } else if (job !== "ci-gate" && /^\s*(needs|if):/m.test(header ?? "")) {
      fail(`${job} must not depend on other test results`);
    }
  }
  const nativeHeader = jobs.get("tauri-desktop-native")?.header;
  requireLines(nativeHeader, ["fail-fast: false", "os: [macos-15-intel, windows-latest]", "runs-on: ${{ matrix.os }}"], "native desktop matrix");
  const nativeNode = byId("tauri-desktop-native", "native-node");
  requireLines(nativeNode, ["uses: actions/setup-node@v7", "node-version: 24"], "native executor Node runtime");
  if (/^\s*if:/m.test(nativeNode ?? "")) fail("native executor Node runtime must not be conditionally skipped");
  const nativePython = byId("tauri-desktop-native", "native-python");
  requireLines(nativePython, ["uses: actions/setup-python@v6", 'python-version: "3.12"'], "native Hub protocol fixture Python runtime");
  if (/^\s*if:/m.test(nativePython ?? "")) fail("native Hub protocol fixture Python runtime must not be conditionally skipped");
  requireLines(byId("tauri-desktop-native", "native-windows-python3"), [
    "if: ${{ !cancelled() && runner.os == 'Windows' }}", "shell: pwsh",
    "$python3 = Join-Path $env:pythonLocation 'python3.exe'",
    "Copy-Item (Join-Path $env:pythonLocation 'python.exe') $python3",
    "python3 --version",
  ], "native Windows Hub protocol fixture executable");

  for (const cmd of [
    "node scripts/bump-version.mjs --check",
    "node scripts/arch-guard.mjs",
    "node scripts/arch-guard.mjs --require-cargo",
    "node --test scripts/arch-guard.test.mjs scripts/arch-guard/arch-guard.test.mjs scripts/arch-guard/ci-contracts.test.mjs scripts/session-domain-guard.test.mjs",
  ]) requireStep("guard", cmd);
  requireStep("rust", "cargo check --workspace --tests --locked");
  requireStep("rust", "cargo clippy --workspace --all-targets --locked -- -D warnings");
  const fixtureCommand = "cargo build -p crossagents-cli -p crossagents-mock-agent --locked";
  const fixtureBuild = requireStep("rust", fixtureCommand);
  const crates = ["core", "api-types", "store-sqlite", "orchestrator", "drivers", "plugins", "link", "cli", "hub", "mock-agent"];
  const crateStep = commandStep("rust", "failed=()");
  const rustSteps = jobs.get("rust")?.steps ?? [];
  if (rustSteps.indexOf(fixtureBuild) >= rustSteps.indexOf(crateStep)) {
    fail("Rust must build the real protocol fixture before running driver integration tests");
  }
  for (const crate of crates) {
    if (!exact(crateStep, `cargo test -p crossagents-${crate} --locked --no-fail-fast || failed+=(crossagents-${crate})`)) {
      fail(`rust must run ${crate === "core" ? "Core" : crate} tests with the full-crate failure aggregate`);
    }
  }
  requireLines(crateStep, [`if: ${independent}`, 'if ((${#failed[@]})); then', "exit 1"], "Full crate tests");
  const bindings = requireStep("rust", "rm -rf packages/protocol/bindings/*", independent, "Clean ts-rs bindings regeneration check");
  requireLines(bindings, [
    "cargo test -p crossagents-api-types --locked -- --nocapture",
    "git diff --exit-code packages/protocol/bindings/",
    'test -z "$(git status --porcelain packages/protocol/bindings/)"',
  ], "Clean ts-rs bindings regeneration check");

  for (const cmd of [
    "cargo clippy --manifest-path crates/link-wasm/Cargo.toml --all-targets --locked -- -D warnings",
    "cargo test --manifest-path crates/link-wasm/Cargo.toml --locked",
  ]) requireStep("wasm", cmd);
  const desktopClippy = "cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --features bundled-hub --all-targets --locked -- -D warnings";
  const desktopTests = "cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --features bundled-hub --locked";
  for (const cmd of [
    desktopClippy, desktopTests,
    "cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml --features bundled-hub --locked",
    "cargo clippy --manifest-path apps/mobile/src-tauri/Cargo.toml --all-targets -- -D warnings",
    "cargo test --manifest-path apps/mobile/src-tauri/Cargo.toml",
  ]) requireStep("tauri-desktop", cmd);
  for (const cmd of [
    "cargo check --workspace --tests --locked", desktopClippy, desktopTests,
    "cargo test -p crossagents-drivers --lib --locked cursor_native::tests::acp::",
    "cargo test -p crossagents-store-sqlite --lib --locked session_domain_migration_preserves_identity_and_rejects_conversion",
    "cargo test -p crossagents-mock-agent --test work_start --locked",
    "cargo test -p crossagents-hub --test api --locked work_admission::staged_team_session_is_not_another_kind_of_solo_chat -- --exact",
    "cargo test -p crossagents-cli --test exec --locked exec_",
    "cargo test -p crossagents-core --test exec_tree --locked",
    "cargo test -p crossagents-core --test exec_locks --locked",
    "cargo test -p crossagents-core --test exec_kill_regression --locked",
    "cargo test -p crossagents-core --test lock_kill_race --locked",
    "cargo test -p crossagents-orchestrator --lib --locked verify::tests::",
    "cargo test -p crossagents-orchestrator --lib --locked tests_verification::tests_checks::",
    "cargo test -p crossagents-core --lib --locked check_result_tests::",
    "cargo test -p crossagents-api-types --lib --locked trace::tests::",
    "cargo test -p crossagents-mock-agent --test collab --locked launched_agent_receives_the_hubs_executor_and_checkout_resources",
    "cargo test -p crossagents-mock-agent --test continuation_wait --locked",
    "cargo test -p crossagents-mock-agent --test review_workspace --locked",
    "cargo test -p crossagents-mock-agent --test tool_lifecycle --locked",
    "cargo test -p crossagents-hub --test tool_lifecycle --locked",
    "cargo test -p crossagents-mock-agent --test approval_lifecycle --locked",
    "cargo test -p crossagents-mock-agent --test mcp_execution_evidence --locked",
    "cargo test -p crossagents-mock-agent --test landing --locked",
    "cargo test -p crossagents-orchestrator --lib --locked tests_verification::tests_finish::",
    "cargo test -p crossagents-store-sqlite --lib --locked tests::notices::approval_receipt_is_single_settlement_with_independent_delivery -- --exact",
    "cargo test -p crossagents-mock-agent --test host_commit_evidence --locked",
    "cargo test -p crossagents-store-sqlite --lib --locked tests::host_receipts::sqlite_receipts_are_contiguous_durable_and_scoped_to_a_physical_epoch -- --exact",
    "cargo test -p crossagents-drivers --test host_receipt_process --locked",
    ...nativeHostCases.map(([, name]) => `cargo test -p crossagents-drivers --lib --locked ${name} -- --exact`),
  ]) requireStep("tauri-desktop-native", cmd);
  const nativeFixtureBuild = requireStep("tauri-desktop-native", fixtureCommand);
  const nativeFixtureTest = commandStep("tauri-desktop-native", "cargo test -p crossagents-drivers --test host_receipt_process --locked");
  const nativeSteps = jobs.get("tauri-desktop-native")?.steps ?? [];
  if (nativeSteps.indexOf(nativeFixtureBuild) >= nativeSteps.indexOf(nativeFixtureTest)) {
    fail("Native host receipt fixture must be built before its driver integration test");
  }

  for (const [job, commands] of Object.entries({
    gui: ["npm --prefix apps/gui run typecheck"],
    browser: ["npm --prefix apps/gui run test:browser-ui", "npm --prefix apps/gui run test:browser-page"],
  })) {
    requireNpmInstall(job);
    for (const cmd of commands) requireStep(job, cmd, after("npm"));
  }
  const guiRust = byId("gui", "gui-rust-toolchain");
  if (!exact(guiRust, `if: ${independent}`) || stepRun(guiRust) !== "|\n          rustup install\n          cargo --version") {
    fail("GUI Rust toolchain must explicitly install the repository toolchain and verify Cargo independently");
  }
  const guiUnit = requireStep("gui", "npm --prefix apps/gui test",
    "${{ !cancelled() && steps.npm.outcome == 'success' && steps.gui-rust-toolchain.outcome == 'success' }}");
  const guiSteps = jobs.get("gui")?.steps ?? [];
  const guiCheckout = guiSteps.find(step => exact(step, "uses: actions/checkout@v7"));
  if (!guiCheckout || !guiRust || !guiUnit || guiSteps.indexOf(guiRust) <= guiSteps.indexOf(guiCheckout) || guiSteps.indexOf(guiRust) >= guiSteps.indexOf(guiUnit)) {
    fail("GUI Rust toolchain must be initialized after checkout and before the parallel unit tests");
  }
  requireStep("gui", "node --test packages/core/src/host.test.ts apps/mobile/scripts/patch-android-manifest.test.mjs");

  const artifacts = [
    ["gui", "apps/gui/dist", "npm --prefix apps/gui run build", "real-hub-e2e"],
    ["desktop", "apps/desktop/dist", "npm --prefix apps/desktop run build:frontend", "multi-host-e2e"],
    ["android", "apps/mobile/dist", "npm --prefix apps/mobile run build", "multi-host-e2e"],
    ["web", "apps/web/dist", "npm --prefix apps/web run build", "real-hub-e2e"],
  ];
  requireNpmInstall("bundles");
  for (const [kind, path, cmd, consumer] of artifacts) {
    const condition = kind === "web"
      ? "${{ !cancelled() && steps.npm.outcome == 'success' && (steps.wasm-pkg-cache.outputs.cache-hit == 'true' || steps.wasm-build.outcome == 'success') }}"
      : after("npm");
    requireLines(byId("bundles", `build-${kind}`), [`run: ${cmd}`, `if: ${condition}`], `Build ${kind} bundle`);
    requireLines(byId("bundles", `upload-${kind}`), [
      `if: ${after(`build-${kind}`)}`, "uses: actions/upload-artifact@v7",
      `name: e2e-${kind}-bundle`, `path: ${path}`, "if-no-files-found: error",
    ], `Upload ${kind} bundle`);
    requireLines(jobs.get("bundles")?.header, [`${kind}: \${{ steps.upload-${kind}.outcome }}`], `Output ${kind} bundle`);
    requireLines(byId(consumer, `download-${kind}`), [
      `if: \${{ !cancelled() && needs.bundles.outputs.${kind} == 'success' }}`,
      "uses: actions/download-artifact@v8", `name: e2e-${kind}-bundle`, `path: ${path}`,
    ], `Download ${kind} bundle`);
  }
  requireLines(byId("bundles", "wasm-pkg-cache"), [
    `if: ${independent}`, "uses: actions/cache@v6", "path: packages/link-wasm/pkg",
    "key: ${{ runner.os }}-wasm-pkg-${{ hashFiles('crates/link-wasm/**', 'crates/link/Cargo.toml', 'crates/link/src/**', 'Cargo.lock') }}",
  ], "WASM package cache");
  const wasmSteps = [
    ["wasm-toolchain", "${{ !cancelled() && steps.wasm-pkg-cache.outcome == 'success' && steps.wasm-pkg-cache.outputs.cache-hit != 'true' }}", "rustup target add wasm32-unknown-unknown"],
    ["wasm-rust-cache", after("wasm-toolchain"), "shared-key: wasm32", "cache-on-failure: true"],
    ["wasm-system", after("wasm-rust-cache"), "run: sudo apt-get update && sudo apt-get install -y clang binaryen"],
    ["wb-ver", after("wasm-system"), 'echo "version=${WB_VER}" >> "$GITHUB_OUTPUT"'],
    ["wb-cache", after("wb-ver"), "path: ~/.cache/wasm-bindgen", "key: ${{ runner.os }}-wasm-bindgen-${{ steps.wb-ver.outputs.version }}"],
    ["wb-install", after("wb-cache"), '"$WB_DIR/wasm-bindgen" --version'],
  ];
  for (const [id, condition, ...checks] of wasmSteps) {
    requireLines(byId("bundles", id), [`if: ${condition}`, ...checks], id);
  }
  requireLines(byId("bundles", "wasm-build"), [
    `if: ${after("wb-install")}`, "working-directory: crates/link-wasm", "cargo build --release --target wasm32-unknown-unknown --locked",
  ], "WASM bundle build");

  requireLines(byId("real-hub-e2e", "hub-build"), ["run: cargo build -p crossagents-cli --bin crossagents --locked"], "Shared Hub binary");
  requireLines(byId("real-hub-e2e", "mock-agent-build"), [
    `if: ${independent}`, "run: cargo build -p crossagents-mock-agent --locked",
  ], "Real-Hub mock agent binary");
  const realScenarios = {
    "http-routes": null, "command-log": null, pdf: null, "sse-revocation": null,
    wide: "gui", narrow: "gui", web: "web", mismatch: "gui", "mobile-resume": null,
    "setting-row": "gui", "notification-identity": "gui", "composer-desktop": "gui", "composer-mobile": "gui",
    "queue-desktop": "gui", "queue-narrow": "gui", "queue-web": "web", "verification-outcome": "gui",
    "approval-desktop": "gui", "approval-narrow": "gui", "approval-web": "web", "browser-isolation": "gui",
  };
  for (const [job, scenarios] of Object.entries({ "multi-host-e2e": { desktop: "desktop", android: "android" }, "real-hub-e2e": realScenarios })) {
    for (const [id, bundle] of Object.entries(scenarios)) {
      const real = job === "real-hub-e2e";
      const mockAgent = id === "browser-isolation" || id === "verification-outcome" || (id.startsWith("queue-") || id.startsWith("approval-")) ? " && steps.mock-agent-build.outcome == 'success'" : "";
      const condition = real
        ? `\${{ !cancelled() && steps.hub-build.outcome == 'success'${bundle ? ` && steps.download-${bundle}.outcome == 'success'` : ""}${mockAgent} }}`
        : after(`download-${bundle}`);
      const runner = id === "browser-isolation"
        ? "node apps/gui/scripts/e2e-real-hub/browser-isolation.mjs"
        : `npm --prefix apps/gui run test:e2e${real ? ":real-hub" : ""} -- --scenario=${id}`;
      const cmd = `${real ? "CROSSAGENTS_BIN=./target/debug/crossagents " : ""}${runner} 2>&1 | tee e2e-logs/${id}.log`;
      const step = byId(job, id);
      requireLines(step, [`if: ${condition}`, "shell: bash", cmd], `${job} scenario ${id}`);
      if (id.startsWith("composer-")) {
        requireLines(step, ["REAL_HUB_VISUAL_DIR: ${{ github.workspace }}/e2e-visuals"], `${id} visual output`);
      }
    }
    const summary = jobs.get(job)?.steps.find(step => step.startsWith("name: Report required E2E scenarios\n"));
    requireLines(summary, [
      "if: always()", "STEPS: ${{ toJSON(steps) }}",
      `const required = ${JSON.stringify(Object.keys(scenarios)).replaceAll(",", ", ")};`,
      'if (state !== "PASS") process.exitCode = 1;',
    ], `${job} required scenario report`);
    const logs = jobs.get(job)?.steps.find(step => step.startsWith("name: Upload scenario logs\n"));
    requireLines(logs, ["if: always()", "uses: actions/upload-artifact@v7", "path: e2e-logs"], `${job} diagnostics`);
  }

  const visuals = jobs.get("real-hub-e2e")?.steps.find(step => step.startsWith("name: Upload composer viewport screenshots\n"));
  requireLines(visuals, [
    "if: always()", "uses: actions/upload-artifact@v7", "name: real-hub-composer-visuals", "path: e2e-visuals/*.png",
  ], "Real-Hub composer visual artifacts");

  const gate = jobs.get("ci-gate");
  requireLines(gate?.header, [`needs: [${requiredJobs.join(", ")}]`, "if: always()"], "CI gate");
  requireLines(gate?.steps[0], [
    "RESULTS: ${{ toJSON(needs) }}",
    `jq -e 'length == 10 and all(.[]; .result == "success")' <<< "$RESULTS"`,
  ], "CI gate failure propagation");
  return failures;
}

export function checkCiWorkflows(root = DEFAULT_ROOT) {
  const failures = [];

  // 8c. .github/workflows/ci.yml must run full-crate Rust, Android, Desktop Tauri, WASM, GUI, E2E & Real-Hub E2E tests
  const ciPath = resolve(root, ".github/workflows/ci.yml");
  if (!existsSync(ciPath)) {
    failures.push("Baseline CI wiring: missing .github/workflows/ci.yml");
  } else {
    const ci = readFileSync(ciPath, "utf8").replace(/^\s*#.*$/gm, "");
    failures.push(...checkRequiredCiLanes(ci));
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
    "crates/mock-agent/tests/approval_lifecycle.rs",
    "crates/mock-agent/tests/host_commit_evidence.rs",
    "crates/drivers/tests/acp_process.rs",
    "crates/drivers/tests/codex_process.rs",
    "crates/drivers/tests/host_receipt_process.rs",
    "crates/store-sqlite/src/tests/host_receipts.rs",
    "crates/hub/tests/api/work_admission.rs",
    ...new Set(nativeExecutionCases.map(([file]) => file)),
    "apps/desktop/src-tauri/src/remote/tests.rs",
    "apps/mobile/src-tauri/src/pool.rs",
    "apps/gui/src/lib/hostScope.test.ts",
    "apps/gui/src/remote/slotMachine.test.ts",
    "apps/gui/src/remote/remoteBridge.test.ts",
    "apps/gui/scripts/e2e-multihost.mjs",
    "apps/gui/scripts/e2e-multihost/domain-fixture.ts",
    "apps/gui/scripts/e2e-multihost/transcript-fixture.ts",
    "apps/gui/scripts/e2e-real-hub.mjs",
    "apps/gui/scripts/e2e-real-hub/workspace-label.mjs",
    "apps/gui/scripts/e2e-real-hub/queue-lifecycle.mjs",
    "apps/gui/scripts/e2e-real-hub/verification-outcome.mjs",
    "apps/gui/scripts/e2e-real-hub/approval-evidence.mjs",
    "apps/gui/src/lib/executionOutcome.test.ts",
    "apps/gui/scripts/e2e-real-hub/overlay-contract.mjs",
    "apps/gui/scripts/e2e-real-hub/detail-interaction.mjs",
    "apps/gui/scripts/e2e-real-hub/tool-evidence.mjs",
    "apps/gui/scripts/e2e-real-hub/work-context.mjs",
    "apps/gui/scripts/e2e-real-hub/title-editor.mjs",
    "scripts/arch-guard.test.mjs",
    "scripts/arch-guard/ci-contracts.test.mjs",
  ];
  let presentTests = 0;
  for (const rel of requiredTests) {
    if (existsSync(resolve(root, rel))) {
      presentTests++;
    } else {
      failures.push(`Baseline test pyramid: required test file missing '${rel}'`);
    }
  }
  for (const [cases, label] of [[nativeHostCases, "Native host evidence"], [nativeExecutionCases, "Native execution evidence"], [directProtocolCases, "Driver process evidence"]]) {
    for (const [file, selector] of cases) {
      const path = resolve(root, file);
      const source = existsSync(path) ? stripComments(readFileSync(path, "utf8"), { rust: true }) : "";
      const name = selector.split("::").at(-1);
      const declaration = new RegExp(`^\\s*#\\[(?:tokio::)?test\\]\\s*(?:async )?fn ${name}\\(`, "m");
      if (!declaration.test(source)) {
        failures.push(`${label}: ${file} must declare test ${selector}`);
      }
    }
  }
  for (const [file, name] of nativeExecutionModules) {
    const path = resolve(root, file);
    const source = existsSync(path) ? stripComments(readFileSync(path, "utf8"), { rust: true }) : "";
    if (!source.split("\n").map(line => line.trim()).includes(`mod ${name};`)) {
      failures.push(`Native execution evidence: ${file} must declare module ${name}`);
    }
  }

  // The queue regression owns its configured protocol fixture; all three registrations
  // must execute it through the shared runner's watchdog, using their actual bundle.
  const runnerPath = resolve(root, "apps/gui/scripts/e2e-real-hub.mjs");
  const runner = existsSync(runnerPath) ? stripComments(readFileSync(runnerPath, "utf8"), { backticks: true }) : "";
  const runnerLines = runner.split("\n").map(line => line.trim());
  const requiredQueueWiring = [
    'import { runQueueLifecycle } from "./e2e-real-hub/queue-lifecycle.mjs";',
    '"queue-desktop": { bundle: "gui", runWithBinary: (binPath, startHub) => runQueueLifecycle(binPath, { width: 1280, web: false, startHub }) },',
    '"queue-narrow": { bundle: "gui", runWithBinary: (binPath, startHub) => runQueueLifecycle(binPath, { width: 390, web: false, startHub }) },',
    '"queue-web": { bundle: "web", runWithBinary: (binPath, startHub) => runQueueLifecycle(binPath, { width: 390, web: true, startHub }) },',
    'await scenario.runWithBinary(binPath, startHub);',
    'const deadline = setTimeout(() => void abort("timed out after 90s", 2), 90_000);',
  ];
  for (const line of requiredQueueWiring) {
    if (!runnerLines.includes(line)) failures.push(`Queue lifecycle E2E: missing runner wiring '${line}'`);
  }

  for (const line of [
    'import { runVerificationOutcome } from "./e2e-real-hub/verification-outcome.mjs";',
    '"verification-outcome": { bundle: "gui", runWithBinary: (binPath, startHub) => runVerificationOutcome(binPath, startHub) },',
  ]) {
    if (!runnerLines.includes(line)) failures.push(`Verification outcome E2E: missing runner wiring '${line}'`);
  }

  for (const line of [
    'import { runApprovalEvidence } from "./e2e-real-hub/approval-evidence.mjs";',
    '"approval-desktop": { bundle: "gui", runWithBinary: (binPath, startHub) => runApprovalEvidence(binPath, startHub) },',
    '"approval-narrow": { bundle: "gui", runWithBinary: (binPath, startHub) => runApprovalEvidence(binPath, startHub, { width: 390 }) },',
    '"approval-web": { bundle: "web", runWithBinary: (binPath, startHub) => runApprovalEvidence(binPath, startHub, { width: 390, web: true }) },',
  ]) {
    if (!runnerLines.includes(line)) failures.push(`Approval evidence E2E: missing runner wiring '${line}'`);
  }

  // Each required Real-Hub browser entry must exercise the shared contracts with its real fixtures.
  for (const [file, entry, browser, errors, mobile] of [
    ["chrome-tests.mjs", "runWideChromeDom", "page", "consoleErrors", false],
    ["chrome-tests.mjs", "runNarrowChromeDom", "phone", "mobileErrors", true],
    ["web-tests.mjs", "verifyWebClient", "page", "consoleErrors", true],
  ]) {
    const path = resolve(root, "apps/gui/scripts/e2e-real-hub", file);
    const source = existsSync(path) ? stripComments(readFileSync(path, "utf8"), { backticks: true }) : "";
    const body = source.match(new RegExp(`^export async function ${entry}\\b[\\s\\S]*?^}`, "m"))?.[0] ?? "";
    const lines = body.split("\n").map(line => line.trim());
    if (!lines.includes(`await verifyWorkspaceLabel(${browser}, hub, ${errors});`)) {
      failures.push(`Workspace label E2E: ${entry} must await verifyWorkspaceLabel`);
    }
    if (!lines.includes(`await verifyOverlayContract(${browser}, ${mobile}, ${errors}, workContext);`)) {
      failures.push(`Overlay contract E2E: ${entry} must await verifyOverlayContract with its browser and work fixture`);
    }
    const detailFixture = "const detailFixture = await createDetailInteractionFixture(hub, agent.cwd);";
    const detailCall = `await verifyDetailInteraction(${browser}, detailFixture, ${mobile}, ${errors});`;
    const fixtureIndex = lines.indexOf(detailFixture);
    const detailIndex = lines.indexOf(detailCall);
    if (fixtureIndex < 0) {
      failures.push(`Detail interaction E2E: ${entry} must await createDetailInteractionFixture with its Hub and agent cwd`);
    }
    if (detailIndex <= fixtureIndex || lines.lastIndexOf(detailCall) !== detailIndex) {
      failures.push(`Detail interaction E2E: ${entry} must await verifyDetailInteraction once with its browser, real fixture, mode and errors`);
    }

    const toolFixture = "const toolFixture = await createToolEvidenceFixture(hub, agent.cwd);";
    const toolCall = `await verifyToolEvidence(${browser}, toolFixture, ${errors});`;
    const toolFixtureIndex = lines.indexOf(toolFixture);
    const toolIndex = lines.indexOf(toolCall);
    if (toolFixtureIndex < 0 || lines.lastIndexOf(toolFixture) !== toolFixtureIndex) {
      failures.push(`Tool evidence E2E: ${entry} must await createToolEvidenceFixture once with its Hub and agent cwd`);
    }
    if (toolIndex <= toolFixtureIndex || lines.lastIndexOf(toolCall) !== toolIndex) {
      failures.push(`Tool evidence E2E: ${entry} must await verifyToolEvidence once with its browser, real fixture and errors`);
    }

    if (file === "chrome-tests.mjs") {
      const approvalFixture = "const approvalFixture = await createApprovalEvidenceFixture(hub, agent.cwd);";
      const approvalCall = `await verifyApprovalEvidence(${browser}, hub, approvalFixture, ${errors}${mobile ? ", true" : ""});`;
      const approvalFixtureIndex = lines.indexOf(approvalFixture);
      const approvalIndex = lines.indexOf(approvalCall);
      if (approvalFixtureIndex < 0 || lines.lastIndexOf(approvalFixture) !== approvalFixtureIndex ||
          approvalIndex <= approvalFixtureIndex || lines.lastIndexOf(approvalCall) !== approvalIndex) {
        failures.push(`Approval evidence E2E: ${entry} must await the real stored receipt fixture and regression once`);
      }
    }
    const workFixture = lines.indexOf("const workContext = await createWorkContext(hub);");
    const workCall = `await verifyWorkContext(${browser}, workContext, agent, ${mobile}, ${errors});`;
    const workIndex = lines.indexOf(workCall);
    if (workFixture < 0 || workIndex <= workFixture || lines.lastIndexOf(workCall) !== workIndex) {
      failures.push(`Title editor E2E: ${entry} must await verifyWorkContext with its real work fixture, solo agent and mode`);
    }
  }
  for (const file of ["chrome-tests.mjs", "web-tests.mjs"]) {
    const path = resolve(root, "apps/gui/scripts/e2e-real-hub", file);
    const source = existsSync(path) ? stripComments(readFileSync(path, "utf8"), { backticks: true }) : "";
    const lines = source.split("\n");
    if (!lines.includes('import { verifyOverlayContract } from "./overlay-contract.mjs";')) {
      failures.push(`Overlay contract E2E: ${file} must import verifyOverlayContract`);
    }
    if (!lines.includes('import { createDetailInteractionFixture, verifyDetailInteraction } from "./detail-interaction.mjs";')) {
      failures.push(`Detail interaction E2E: ${file} must import createDetailInteractionFixture and verifyDetailInteraction`);
    }
    if (!lines.includes('import { createToolEvidenceFixture, verifyToolEvidence } from "./tool-evidence.mjs";')) {
      failures.push(`Tool evidence E2E: ${file} must import createToolEvidenceFixture and verifyToolEvidence`);
    }
    if (file === "chrome-tests.mjs" && !lines.includes('import { createApprovalEvidenceFixture, verifyApprovalEvidence } from "./approval-evidence.mjs";')) {
      failures.push("Approval evidence E2E: chrome-tests.mjs must import the real receipt fixture and regression");
    }
    const workImport = file === "chrome-tests.mjs"
      ? 'import { createWorkContext, verifyConversationActivity, verifyWorkContext } from "./work-context.mjs";'
      : 'import { createWorkContext, verifyWorkContext } from "./work-context.mjs";';
    if (!lines.includes(workImport)) {
      failures.push(`Title editor E2E: ${file} must import createWorkContext and verifyWorkContext`);
    }
  }

  const workContextPath = resolve(root, "apps/gui/scripts/e2e-real-hub/work-context.mjs");
  const workContext = existsSync(workContextPath) ? stripComments(readFileSync(workContextPath, "utf8"), { backticks: true }) : "";
  if (!workContext.split("\n").includes('import { verifyTitleEditor } from "./title-editor.mjs";')) {
    failures.push("Title editor E2E: work-context.mjs must import verifyTitleEditor");
  }
  const workBody = workContext.match(/^export async function verifyWorkContext\b[\s\S]*?^}/m)?.[0] ?? "";
  const titleCall = "await verifyTitleEditor(page, fixture, solo, narrow, consoleErrors);";
  const titleLines = workBody.split("\n").map(line => line.trim());
  if (!titleLines.includes(titleCall) || titleLines.indexOf(titleCall) !== titleLines.lastIndexOf(titleCall)) {
    failures.push("Title editor E2E: verifyWorkContext must await verifyTitleEditor once with its browser, fixture, solo agent, narrow mode and errors");
  }

  const chromePath = resolve(root, "apps/gui/scripts/e2e-real-hub/chrome-tests.mjs");
  if (existsSync(chromePath)) {
    const chrome = stripComments(readFileSync(chromePath, "utf8"), { backticks: true });
    if (/\.pane\s+\.rail\b/.test(chrome)) {
      failures.push("Tool column E2E: obsolete session rail selector must be removed");
    }
  }

  // 8b. apps/gui/package.json must wire remote tests, simulated E2E & real-Hub E2E scripts
  const pkgPath = resolve(root, "apps/gui/package.json");
  if (!existsSync(pkgPath)) {
    failures.push("Baseline test pyramid: missing apps/gui/package.json");
  } else {
    const pkg = JSON.parse(readFileSync(pkgPath, "utf8"));
    if (pkg.scripts?.typecheck !== "tsc --noEmit") {
      failures.push("Multihost fixture typecheck: GUI typecheck must run tsc --noEmit with its full project config");
    }
    const testScript = String(pkg.scripts?.test ?? "");
    if (!testScript.includes("src/remote/*.test.ts")) {
      failures.push("Baseline test pyramid: apps/gui/package.json scripts.test must include 'src/remote/*.test.ts'");
    }
    for (const [name, command] of [
      ["test:e2e", "node scripts/e2e-multihost.mjs"],
      ["test:e2e:real-hub", "node scripts/e2e-real-hub.mjs"],
      ["test:browser-ui", 'node --test --test-concurrency=1 "scripts/browser-tests/*.test.ts"'],
      ["test:browser-page", "node --test scripts/browser-page.test.mjs"],
    ]) {
      if (pkg.scripts?.[name] !== command) {
        failures.push(`Baseline test pyramid: apps/gui/package.json scripts['${name}'] must run ${command}`);
      }
    }
  }

  const tsConfigPath = resolve(root, "apps/gui/tsconfig.json");
  if (!existsSync(tsConfigPath)) {
    failures.push("Multihost fixture typecheck: missing GUI tsconfig.json");
  } else {
    const config = JSON.parse(readFileSync(tsConfigPath, "utf8"));
    const options = config.compilerOptions;
    if (!config.include?.includes("scripts/e2e-multihost/*.ts") || config.exclude?.length ||
        options?.strict !== true || options.noImplicitAny === false || options.strictNullChecks === false || options.noCheck === true) {
      failures.push("Multihost fixture typecheck: GUI tsconfig must include the fixture sources in strict typechecking");
    }
  }

  failures.push(...checkHostLayout(root).failures, ...checkCiWorkflows(root).failures);

  return {
    failures,
    notes: [],
    summary: `contractTests=${presentTests}/${requiredTests.length}, ciWired=${failures.length === 0}`,
  };
}
