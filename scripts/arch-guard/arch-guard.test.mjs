import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  checkCratePubLeaks,
  checkGuiLayerEdges,
  checkHubPubLeaks,
  checkHubTransportLayering,
  checkSqlxEncapsulation,
} from "./axis1-boundaries.mjs";
import {
  checkLegacyCompat,
  checkTauriRawJsonCommands,
  checkWireTyping,
  countTsAnyEscapeHatches,
} from "./axis3-parity.mjs";
import { checkRustProdExpects, checkRustProdUnwraps } from "./axis4-runtime.mjs";
import { checkAxis6, checkAxis8, checkCiWorkflows, checkHostLayout, checkLegacyTerminology } from "./axis5-8-guards.mjs";
import { buildGuiGraph, resolveTsImport } from "./graph.mjs";

function makeTempRepo(files) {
  const root = mkdtempSync(join(tmpdir(), "arch-guard-unit-"));
  for (const [rel, content] of Object.entries(files)) {
    const abs = join(root, rel);
    mkdirSync(join(abs, ".."), { recursive: true });
    writeFileSync(abs, content, "utf8");
  }
  return root;
}

test("checkRustProdExpects catches production .expect() while ignoring comments and #[cfg(test)]", () => {
  const root = makeTempRepo({
    "crates/drivers/src/lib.rs": `
      // Some("x").expect("comment ignored")
      pub fn prod() {
        let _ = Some(1).expect("boom");
      }
      #[cfg(test)]
      mod tests {
        #[test]
        fn ok() {
          let _ = Some(2).expect("test allowed");
        }
      }
    `,
    "apps/desktop/src-tauri/src/main.rs": `
      fn main() {
        let _ = Some(3).expect("init");
      }
    `,
  });

  try {
    const reportOnly = checkRustProdExpects(root, {});
    assert.equal(reportOnly.ok, true);
    assert.equal(reportOnly.expectSummary["crates/drivers/src"], 1);
    assert.equal(reportOnly.expectSummary["apps/desktop/src-tauri/src"], 1);

    const enforced = checkRustProdExpects(root, {
      axis4: {
        rustProdExpects: {
          "crates/drivers/src": 0,
          "apps/desktop/src-tauri/src": 0,
        },
      },
    });
    assert.equal(enforced.ok, false);
    assert.equal(enforced.failures.length, 2);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkRustProdUnwraps reports crates/cli/src and crates/mock-agent/src and enforces when configured", () => {
  const root = makeTempRepo({
    "crates/cli/src/main.rs": "fn main() { let _ = Some(1).unwrap(); }\n",
    "crates/mock-agent/src/lib.rs": "pub fn run() { let _ = Some(2).unwrap(); }\n",
  });
  try {
    const unconfigured = checkRustProdUnwraps(root, { axis4: { rustProdUnwraps: {} } });
    assert.equal(unconfigured.unwrapSummary["crates/cli/src"], 1);
    assert.equal(unconfigured.unwrapSummary["crates/mock-agent/src"], 1);
    assert.equal(unconfigured.failures.length, 0);

    const configured = checkRustProdUnwraps(root, {
      axis4: { rustProdUnwraps: { "crates/cli/src": 0, "crates/mock-agent/src": 0 } },
    });
    assert.equal(configured.failures.length, 2);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkCratePubLeaks counts bare pub items per crate and enforces the ratchet only when max is set", () => {
  const leaky = `
      // pub fn commented() {}
      pub fn leaked_fn() {}
      pub struct LeakedStruct;
      pub(crate) fn scoped() {}
      #[cfg(test)]
      mod tests {
        pub fn test_helper() {}
      }
    `;
  const root = makeTempRepo({
    "crates/orchestrator/src/engine/mod.rs": leaky,
    "crates/drivers/src/lib.rs": leaky,
    "crates/plugins/src/lib.rs": "pub fn one() {}\n",
  });
  try {
    const reportOnly = checkCratePubLeaks(root, "crates/orchestrator/src", "Orchestrator", undefined);
    assert.equal(reportOnly.ok, true);
    assert.equal(reportOnly.count, 2);

    const enforced = checkCratePubLeaks(root, "crates/orchestrator/src", "Orchestrator", 0);
    assert.equal(enforced.ok, false);
    assert.equal(enforced.failures.length, 1);

    const drivers = checkCratePubLeaks(root, "crates/drivers/src", "Drivers", 1);
    assert.equal(drivers.count, 2);
    assert.equal(drivers.ok, false);
    assert.ok(drivers.failures[0].includes("Drivers bare pub leaks"));

    const plugins = checkCratePubLeaks(root, "crates/plugins/src", "Plugins", 1);
    assert.equal(plugins.count, 1);
    assert.equal(plugins.ok, true);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkLegacyCompat bans renamed/deleted hub symbols but ignores comments, tests, SQL migrations and arch-guard", () => {
  const root = makeTempRepo({
    "crates/core/src/event.rs": `
      // EventKind::NodeChanged and "node.changed" in a comment are fine
      pub fn bad() -> EventKind { EventKind::NodeChanged }
      pub const WIRE: &str = "node.changed";
    `,
    "crates/core/src/run.rs": "pub fn f(r: &Run) -> bool { r.in_place }\npub struct R { pub in_place: bool }\n",
    "crates/core/src/device.rs": "pub fn f(d: &Device) -> bool { d.revoked_at.is_some() }\n",
    "crates/core/src/ok.rs": `
      pub fn fine() -> EventKind { EventKind::HubChanged }
      pub fn sorted_in_place() {}
      #[cfg(test)]
      mod tests { fn t(r: &Run) -> bool { r.in_place } }
    `,
    "crates/store-sqlite/migrations/0004_drop.sql": "UPDATE events SET kind = 'hub.changed' WHERE kind = 'node.changed';\nALTER TABLE devices DROP COLUMN revoked_at;\n",
    "scripts/arch-guard/axis3-parity.mjs": "const a = 'node.changed'; // EventKind::NodeChanged revoked_at: in_place:\n",
    "apps/gui/src/ok.ts": "export const kind = \"hub.changed\";\n",
    "apps/gui/src/bad.ts": "export const kind = \"node.changed\"; export const x = run.in_place; export const y = d.revoked_at;\n",
  });
  try {
    const { ok, failures } = checkLegacyCompat(root);
    assert.equal(ok, false);
    const hit = (label, file) => failures.some((f) => f.includes(label) && f.includes(file));
    assert.ok(hit("NodeChanged", "crates/core/src/event.rs"));
    assert.ok(hit('"node.changed"', "crates/core/src/event.rs"));
    assert.ok(hit("Run::in_place", "crates/core/src/run.rs"));
    assert.ok(hit("Device::revoked_at", "crates/core/src/device.rs"));
    assert.ok(hit('"node.changed"', "apps/gui/src/bad.ts"));
    assert.ok(hit("Run::in_place", "apps/gui/src/bad.ts"));
    assert.ok(hit("Device::revoked_at", "apps/gui/src/bad.ts"));
    assert.equal(failures.length, 7, failures.join("\n"));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkWireTyping bans Json<Value> in hub api (except system.rs) and serde_json::Value in link proto", () => {
  const root = makeTempRepo({
    "crates/hub/src/api/runs.rs": "pub fn h() -> ApiResult<Json<serde_json::Value>> { todo() }\n",
    "crates/hub/src/api/accounts.rs": "use serde_json::Value;\npub fn h() -> ApiResult<Json<Value>> { todo() }\n",
    "crates/hub/src/api/system.rs": "pub fn call_tool(b: Option<Json<serde_json::Value>>) {}\n",
    "crates/hub/src/api/typed.rs": "// Json<Value> in a comment\npub fn h() -> ApiResult<Json<Typed>> { todo() }\n",
    "crates/link/src/proto.rs": "pub struct Reply { pub paired: Option<serde_json::Value> }\n",
  });
  try {
    const { ok, failures } = checkWireTyping(root);
    assert.equal(ok, false);
    assert.equal(failures.length, 3, failures.join("\n"));
    assert.ok(failures.some((f) => f.includes("api/runs.rs")));
    assert.ok(failures.some((f) => f.includes("api/accounts.rs")));
    assert.ok(failures.some((f) => f.includes("link/src/proto.rs")));
    assert.ok(!failures.some((f) => f.includes("system.rs") || f.includes("typed.rs")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }

  const clean = makeTempRepo({
    "crates/link/src/proto.rs": "pub struct Reply { pub paired: Option<PairedCredentials> }\n",
  });
  try {
    assert.equal(checkWireTyping(clean).ok, true);
  } finally {
    rmSync(clean, { recursive: true, force: true });
  }
});

test("checkHubTransportLayering forbids transport from importing api or building a Router", () => {
  const root = makeTempRepo({
    "crates/hub/src/transport/link.rs": "use crate::api::AppState;\n",
    "crates/hub/src/transport/grouped.rs": "use crate::{api, runtime};\n",
    "crates/hub/src/transport/push.rs": "use axum::Router;\npub fn r() -> Router<()> { Router::new() }\n",
    "crates/hub/src/transport/fine.rs": "use crate::runtime::Runtime;\n// use crate::api::AppState;\n",
    "crates/hub/src/api/mod.rs": "use crate::transport::link::x;\nuse axum::Router;\n",
  });
  try {
    const { ok, failures } = checkHubTransportLayering(root);
    assert.equal(ok, false);
    assert.ok(failures.some((f) => f.includes("transport/link.rs") && f.includes("crate::api")));
    assert.ok(failures.some((f) => f.includes("transport/grouped.rs")));
    assert.ok(failures.some((f) => f.includes("transport/push.rs") && f.includes("Router")));
    assert.ok(!failures.some((f) => f.includes("fine.rs") || f.includes("api/mod.rs")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkSqlxEncapsulation bans sqlx re-export and .pool() outside store-sqlite production code", () => {
  const root = makeTempRepo({
    "crates/hub/src/runtime/leak.rs": "fn f(s: &Store) { crossagents_store_sqlite::sqlx::query(\"x\").execute(s.pool()); }\n",
    "apps/desktop/src-tauri/src/leak.rs": "fn f(s: &Store) { let _ = s.pool(); }\n",
    "crates/store-sqlite/src/lib.rs": "impl Store { pub fn pool(&self) {} fn g(&self) { self.pool(); } }\n",
    "crates/hub/src/runtime/tests/mod.rs": "fn t(s: &Store) { s.pool(); }\n",
    "crates/hub/tests/devices.rs": "fn t(s: &Store) { s.pool(); }\n",
    "crates/hub/src/runtime/clean.rs": "#[cfg(test)]\nmod tests { fn t(s: &Store) { s.pool(); } }\n",
  });
  try {
    const { ok, failures } = checkSqlxEncapsulation(root);
    assert.equal(ok, false);
    assert.ok(failures.some((f) => f.includes("runtime/leak.rs") && f.includes("sqlx")));
    assert.ok(failures.some((f) => f.includes("runtime/leak.rs") && f.includes(".pool()")));
    assert.ok(failures.some((f) => f.includes("src-tauri/src/leak.rs") && f.includes(".pool()")));
    assert.equal(failures.length, 3, failures.join("\n"));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("resolveTsImport resolves .d.ts declaration files and their index files", () => {
  const files = new Set([
    "apps/gui/src/bridge.d.ts",
    "apps/gui/src/types/index.d.ts",
    "apps/gui/src/lib/util.ts",
    "apps/gui/src/lib/util.d.ts",
  ]);
  assert.equal(resolveTsImport(files, "apps/gui/src/dev/Mock.ts", "../bridge"), "apps/gui/src/bridge.d.ts");
  assert.equal(resolveTsImport(files, "apps/gui/src/dev/Mock.ts", "../types"), "apps/gui/src/types/index.d.ts");
  assert.equal(resolveTsImport(files, "apps/gui/src/dev/Mock.ts", "../lib/util"), "apps/gui/src/lib/util.ts");
  assert.equal(resolveTsImport(files, "apps/gui/src/dev/Mock.ts", "../missing"), null);
  assert.equal(resolveTsImport(files, "apps/gui/src/dev/Mock.ts", "react"), null);
});

test("countTsAnyEscapeHatches detects all TS any escape-hatch forms", () => {
  const sample = `
    const a: any = 1;
    const b = x as any;
    const c = fn<any>();
    const d: Array<any> = [];
    const e: any[] = [];
    const ok: unknown = 1;
    const anything: string = "anything";
  `;
  assert.equal(countTsAnyEscapeHatches(sample), 5);
});

test("hubPubLeaksIncludeModRs controls whether hub domain mod.rs leaks are counted", () => {
  const root = makeTempRepo({
    "crates/hub/src/transport/mod.rs": "pub fn leaked_in_mod() {}\n",
  });
  const baseRatchet = {
    axis1: {
      hubPubLeaks: { api: 0, runtime: 0, accounts: 0, transport: 0, workspace: 0, plugins: 0, network: 0 },
    },
  };
  try {
    const skipped = checkHubPubLeaks(root, baseRatchet);
    assert.equal(skipped.pubSummary.transport, 0);
    assert.equal(skipped.failures.length, 0);

    const included = checkHubPubLeaks(root, {
      axis1: { ...baseRatchet.axis1, hubPubLeaksIncludeModRs: true },
    });
    assert.equal(included.pubSummary.transport, 1);
    assert.equal(included.failures.some((f) => f.includes("Hub 'transport' bare pub leaks")), true);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkAxis6 scans .kt and .md files for legacy terminology when scanKtAndDocs is enabled", () => {
  const root = makeTempRepo({
    "apps/gui/index.html": '<meta http-equiv="Content-Security-Policy" content="default-src \'self\'; script-src \'self\'">',
    "apps/gui/src/app/AppShell.module.css": ".push { opacity: 1; }",
    "apps/mobile/android-src/KeepAliveService.kt": `
      // 中心电脑 comment ignored
      val text = "正在连接中心电脑"
    `,
    "docs/GUIDE.md": `
      <!-- 远端执行节点 hidden -->
      在远端执行节点上运行
    `,
  });

  try {
    const emptyGraph = { allTsFiles: [] };
    const gatedOff = checkAxis6(root, emptyGraph, { axis6: { scanKtAndDocs: false } });
    assert.deepEqual(gatedOff.failures, []);

    const gatedOn = checkAxis6(root, emptyGraph, { axis6: { scanKtAndDocs: true } });
    assert.equal(gatedOn.failures.length, 2);
    assert.ok(gatedOn.failures.some((f) => f.includes("KeepAliveService.kt")));
    assert.ok(gatedOn.failures.some((f) => f.includes("docs/GUIDE.md")));

    assert.equal(checkLegacyTerminology("// 中心\nval s = \"主机\"", "a.kt", { isKt: true }).length, 0);
    assert.equal(checkLegacyTerminology("<!-- 中心 -->\n主机", "a.md", { isMarkdown: true }).length, 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkTauriRawJsonCommands reports all raw Value commands across desktop and android and enforces when configured", () => {
  const root = makeTempRepo({
    "apps/desktop/src-tauri/src/browser.rs": `
      #[tauri::command]
      pub fn typed_cmd(id: u32) -> Result<String, String> { Ok(id.to_string()) }

      #[tauri::command]
      pub async fn untyped_desktop(input: serde_json::Value) -> Result<Value, String> { Ok(input) }

      fn internal_helper(v: serde_json::Value) -> serde_json::Value { v }
    `,
    "apps/mobile/src-tauri/src/lib.rs": `
      #[tauri::command]
      fn untyped_android(code: String) -> Value { Value::Null }

      #[cfg(test)]
      mod tests {
        #[tauri::command]
        fn test_only() -> Value { Value::Null }
      }
    `,
  });

  try {
    const reportOnly = checkTauriRawJsonCommands(root, {});
    assert.equal(reportOnly.ok, true);
    assert.equal(reportOnly.count, 2);

    const enforced = checkTauriRawJsonCommands(root, {
      axis3: { forbidAllTauriRawJson: true },
    });
    assert.equal(enforced.ok, false);
    assert.equal(enforced.failures.length, 2);
    assert.ok(enforced.failures.some((f) => f.includes("untyped_desktop")));
    assert.ok(enforced.failures.some((f) => f.includes("untyped_android")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkGuiLayerEdges flags ui/ -> shell/ when enabled and enforces maxFeaturesToViews ratchet", () => {
  const root = makeTempRepo({
    "apps/gui/src/shell/AdaptiveSheet.tsx": "export const AdaptiveSheet = () => null;\n",
    "apps/gui/src/ui/Menu.tsx": "import { AdaptiveSheet } from '../shell/AdaptiveSheet';\nexport const Menu = AdaptiveSheet;\n",
    "apps/gui/src/views/Widget.tsx": "export const Widget = () => null;\n",
    "apps/gui/src/features/home/HomePage.tsx": "import { Widget } from '../../views/Widget';\nexport const HomePage = Widget;\n",
    "apps/gui/src/ui/Menu.test.tsx": "import { AdaptiveSheet } from '../shell/AdaptiveSheet';\nvoid AdaptiveSheet;\n",
  });

  try {
    const graph = buildGuiGraph(root);
    const reportOnly = checkGuiLayerEdges(graph, {});
    assert.equal(reportOnly.ok, true);
    assert.equal(reportOnly.uiToShellCount, 1);
    assert.equal(reportOnly.featuresToViewsCount, 1);

    const enforced = checkGuiLayerEdges(graph, {
      axis1: { forbidUiToShell: true, maxFeaturesToViews: 0 },
    });
    assert.equal(enforced.ok, false);
    assert.equal(enforced.failures.length, 2);
    assert.ok(enforced.failures.some((f) => f.includes("ui/ must not import shell/")));
    assert.ok(enforced.failures.some((f) => f.includes("GUI features/ -> views/ edges")));

    const improved = checkGuiLayerEdges(graph, {
      axis1: { forbidUiToShell: false, maxFeaturesToViews: 5 },
    });
    assert.equal(improved.ok, true);
    assert.ok(improved.notes.some((n) => n.includes("improved 5 -> 1")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkCiWorkflows bans macos-latest across all workflow files and requires cargo test -p <crate>", () => {
  const validCi = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
  const validPwa = "key: ${{ hashFiles('crates/link-wasm/**', 'crates/link/src/**', 'Cargo.lock') }}\n";

  const badRoot = makeTempRepo({
    ".github/workflows/ci.yml": validCi.replace(
      "cargo test -p crossagents-core --locked",
      "echo crossagents-core",
    ),
    ".github/workflows/mac.yml": "jobs:\n  build:\n    runs-on: macos-latest\n",
    ".github/workflows/mobile-pwa.yml": validPwa,
  });

  try {
    const res = checkCiWorkflows(badRoot);
    assert.equal(res.ok, false);
    assert.ok(
      res.failures.some((f) => f.includes("Core tests")),
      `expected bare crate name to fail Core tests check, got:\n${res.failures.join("\n")}`,
    );
    assert.ok(
      res.failures.some((f) => f.includes(".github/workflows/mac.yml") && f.includes("macos-latest")),
      `expected macos-latest in mac.yml to fail, got:\n${res.failures.join("\n")}`,
    );
    assert.equal(res.failures.length, 2, res.failures.join("\n"));
  } finally {
    rmSync(badRoot, { recursive: true, force: true });
  }

  const okRoot = makeTempRepo({
    ".github/workflows/ci.yml": validCi,
    ".github/workflows/mac.yml": "jobs:\n  build:\n    runs-on: macos-15-intel\n",
    ".github/workflows/mobile-pwa.yml": validPwa,
  });

  try {
    const res = checkCiWorkflows(okRoot);
    assert.equal(res.ok, true, res.failures.join("\n"));
    const mutations = [
      ["native ACP test removed", "          cargo test -p crossagents-drivers --lib --locked cursor_native::tests::acp::", "          echo skipped"],
      ["native session migration test replaced", "run: cargo test -p crossagents-store-sqlite --lib --locked session_domain_migration_preserves_identity_and_rejects_conversion", "run: echo skipped"],
      ["native work start process test commented", "run: cargo test -p crossagents-mock-agent --test work_start --locked", "# run: cargo test -p crossagents-mock-agent --test work_start --locked"],
      ["native executor tests narrowed to one contract test", "run: cargo test -p crossagents-cli --test exec --locked exec_", "run: cargo test -p crossagents-cli --test exec --locked exec_project_contract_uses_absolute_argv_and_the_declared_locks"],
      ["native executor tree tests removed", "run: cargo test -p crossagents-core --test exec_tree --locked", "run: echo skipped"],
      ["native executor lock tests removed", "run: cargo test -p crossagents-core --test exec_locks --locked", "run: echo skipped"],
      ["native executor kill regression removed", "run: cargo test -p crossagents-core --test exec_kill_regression --locked", "run: echo skipped"],
      ["native shell verification tests removed", "          cargo test -p crossagents-orchestrator --lib --locked verify::tests::", "          echo skipped"],
      ["native task verification receipt tests removed", "          cargo test -p crossagents-orchestrator --lib --locked tests_verification::tests_checks::", "          echo skipped"],
      ["native check result tests removed", "          cargo test -p crossagents-core --lib --locked check_result_tests::", "          echo skipped"],
      ["native command and check trace tests removed", "          cargo test -p crossagents-api-types --lib --locked trace::tests::", "          echo skipped"],
      ["native lock kill race removed", "run: cargo test -p crossagents-core --test lock_kill_race --locked", "run: echo skipped"],
      ["native Node setup skipped", "id: native-node\n        with:", "id: native-node\n        if: false\n        with:"],
      ["native collaboration test removed", "run: cargo test -p crossagents-mock-agent --test collab --locked launched_agent_receives_the_hubs_executor_and_checkout_resources", "run: echo skipped"],
      ["native continuation wait tests removed", "run: cargo test -p crossagents-mock-agent --test continuation_wait --locked", "run: echo skipped"],
      ["native review workspace tests skipped on Windows", "if: ${{ !cancelled() }}\n        shell: bash\n        run: cargo test -p crossagents-mock-agent --test review_workspace --locked", "if: ${{ !cancelled() && runner.os != 'Windows' }}\n        shell: bash\n        run: cargo test -p crossagents-mock-agent --test review_workspace --locked"],
      ["native runtime host adoption tests removed", "run: cargo test -p crossagents-mock-agent --test tool_lifecycle --locked", "run: echo skipped"],
      ["native Hub tool lifecycle tests narrowed", "run: cargo test -p crossagents-hub --test tool_lifecycle --locked", "run: cargo test -p crossagents-hub --test tool_lifecycle --locked durable_reused_calls_orphans_disconnect_and_reopen"],
      ["native Hub protocol Python setup skipped", "id: native-python\n        with:", "id: native-python\n        if: false\n        with:"],
      ["native Windows python3 executable missing", "Copy-Item (Join-Path $env:pythonLocation 'python.exe') $python3", "Write-Output skipped"],
      ["native tool tests merged into one failing shell", "run: cargo test -p crossagents-mock-agent --test tool_lifecycle --locked\n      - name: Native Hub ACP and Codex protocol fixture tests\n        if: ${{ !cancelled() }}\n        shell: bash\n        run: cargo test -p crossagents-hub --test tool_lifecycle --locked", "run: |\n          cargo test -p crossagents-mock-agent --test tool_lifecycle --locked\n          cargo test -p crossagents-hub --test tool_lifecycle --locked"],
      ["session-domain guard missing", " scripts/session-domain-guard.test.mjs", ""],
      ["unit failure blocks bundle creation", "  bundles:\n", "  bundles:\n    needs: gui\n"],
      ["failed build masks unrelated Real-Hub tests", "    needs: bundles\n    if: ${{ !cancelled() }}", "    needs: bundles"],
      ["GUI dependency installation skipped", "id: npm\n        run: npm --prefix apps/gui ci", "id: npm\n        if: false\n        run: npm --prefix apps/gui ci"],
      ["GUI unit failure masks remote tests", "if: ${{ !cancelled() && steps.npm.outcome == 'success' }}", "if: success()"],
      ["native failure masks later process tests", "if: ${{ !cancelled() }}\n        shell: bash\n        run: cargo test -p crossagents-mock-agent --test work_start --locked", "shell: bash\n        run: cargo test -p crossagents-mock-agent --test work_start --locked"],
      ["native tests merged into one failing shell", "        run: |\n          cargo test -p crossagents-drivers --lib --locked cursor_native::tests::acp::\n      - name: Native session identity migration tests\n        if: ${{ !cancelled() }}\n        shell: bash\n        run: cargo test -p crossagents-store-sqlite --lib --locked session_domain_migration_preserves_identity_and_rejects_conversion", "        run: |\n          cargo test -p crossagents-drivers --lib --locked cursor_native::tests::acp::\n          cargo test -p crossagents-store-sqlite --lib --locked session_domain_migration_preserves_identity_and_rejects_conversion"],
      ["native platform fail-fast restored", "fail-fast: false", "fail-fast: true"],
      ["E2E scenario masked by preceding failure", "id: narrow\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-gui.outcome == 'success' }}", "id: narrow\n        if: success()"],
      ["E2E failure ignored", "id: wide\n", "id: wide\n        continue-on-error: true\n"],
      ["E2E scenario replaced by a duplicate", "--scenario=web 2>&1", "--scenario=wide 2>&1"],
      ["E2E shell hides exit code from tee", "shell: bash\n        run: |\n          mkdir -p e2e-logs", "run: |\n          mkdir -p e2e-logs"],
      ["E2E blocked scenario missing from report", 'const required = ["desktop", "android"];', 'const required = ["desktop"];'],
      ["Real-Hub mock agent binary build missing", "run: cargo build -p crossagents-mock-agent --locked", "run: echo skipped"],
      ["Real-Hub mock agent binary build masked by Hub failure", "id: mock-agent-build\n        if: ${{ !cancelled() }}", "id: mock-agent-build\n        if: success()"],
      ["verification outcome E2E runner removed", "npm --prefix apps/gui run test:e2e:real-hub -- --scenario=verification-outcome 2>&1", "echo skipped 2>&1"],
      ["verification outcome E2E missing from required summary", ', "verification-outcome"', ""],
      ["Approval desktop E2E runner replaced", "--scenario=approval-desktop 2>&1", "--scenario=approval-narrow 2>&1"],
      ["Approval narrow missing from required summary", ', "approval-narrow"', ""],
      ["Approval Web uses the GUI bundle prerequisite", "id: approval-web\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-web.outcome == 'success' && steps.mock-agent-build.outcome == 'success' }}", "id: approval-web\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-gui.outcome == 'success' && steps.mock-agent-build.outcome == 'success' }}"],
      ["Browser isolation standalone runner removed", "node apps/gui/scripts/e2e-real-hub/browser-isolation.mjs 2>&1", "echo skipped 2>&1"],
      ["Browser isolation routed through nonexistent shared scenario", "node apps/gui/scripts/e2e-real-hub/browser-isolation.mjs 2>&1", "npm --prefix apps/gui run test:e2e:real-hub -- --scenario=browser-isolation 2>&1"],
      ["Browser isolation runs without mock agent", "id: browser-isolation\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-gui.outcome == 'success' && steps.mock-agent-build.outcome == 'success' }}", "id: browser-isolation\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-gui.outcome == 'success' }}"],
      ["Browser isolation missing from required report", ', "browser-isolation"];', "];"],
      ["SettingRow scenario replaced by another scenario", "--scenario=setting-row 2>&1", "--scenario=wide 2>&1"],
      ["Notification identity scenario masked by preceding failure", "id: notification-identity\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-gui.outcome == 'success' }}", "id: notification-identity\n        if: success()"],
      ["Composer desktop scenario missing", "--scenario=composer-desktop 2>&1", "--scenario=wide 2>&1"],
      ["Composer mobile scenario missing", "--scenario=composer-mobile 2>&1", "--scenario=narrow 2>&1"],
      ["Queue desktop scenario replaced by wide", "--scenario=queue-desktop 2>&1", "--scenario=wide 2>&1"],
      ["Queue narrow scenario replaced by desktop", "--scenario=queue-narrow 2>&1", "--scenario=queue-desktop 2>&1"],
      ["Queue Web scenario replaced by narrow", "--scenario=queue-web 2>&1", "--scenario=queue-narrow 2>&1"],
      ["Queue desktop missing from required report", ', "queue-desktop"', ""],
      ["Queue narrow missing from required report", ', "queue-narrow"', ""],
      ["Queue Web missing from required report", ', "queue-web"', ""],
      ["Queue narrow missing protocol fixture prerequisite", "id: queue-narrow\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-gui.outcome == 'success' && steps.mock-agent-build.outcome == 'success' }}", "id: queue-narrow\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-gui.outcome == 'success' }}"],
      ["Queue Web uses the GUI bundle prerequisite", "id: queue-web\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-web.outcome == 'success' && steps.mock-agent-build.outcome == 'success' }}", "id: queue-web\n        if: ${{ !cancelled() && steps.hub-build.outcome == 'success' && steps.download-gui.outcome == 'success' && steps.mock-agent-build.outcome == 'success' }}"],
      ["SettingRow missing from required report", ', "setting-row"', ""],
      ["Notification identity missing from required report", ', "notification-identity"', ""],
      ["Composer desktop missing from required report", ', "composer-desktop"', ""],
      ["Composer mobile missing from required report", ', "composer-mobile"', ""],
      ["Composer visual output disabled", "REAL_HUB_VISUAL_DIR: ${{ github.workspace }}/e2e-visuals", "REAL_HUB_VISUAL_DIR: ''"],
      ["Composer visual artifact skipped on failure", "name: Upload composer viewport screenshots\n        if: always()", "name: Upload composer viewport screenshots\n        if: success()"],
      ["Composer visual artifact missing PNGs", "path: e2e-visuals/*.png", "path: e2e-visuals/*.log"],
      ["E2E report accepts failure", 'if (state !== "PASS") process.exitCode = 1;', 'process.exitCode = 0;'],
      ["bundle upload swallows missing build", "if-no-files-found: error", "if-no-files-found: ignore"],
      ["wrong bundle path", "path: apps/mobile/dist", "path: apps/gui/dist"],
      ["gate omits required lane", "browser, bundles, multi-host-e2e, real-hub-e2e]", "browser, bundles, real-hub-e2e]"],
      ["gate does not run after failure", "real-hub-e2e]\n    if: always()", "real-hub-e2e]\n    if: success()"],
      ["gate accepts failure", 'all(.[]; .result == "success")', 'any(.[]; .result == "success")'],
      ["time budget relaxed", "timeout-minutes: 25", "timeout-minutes: 26"],
      ["WASM cache loses link source key", "'crates/link/src/**', 'Cargo.lock'", "'Cargo.lock'"],
      ["generation check skips untracked bindings", 'test -z "$(git status --porcelain packages/protocol/bindings/)"', "echo skipped"],
    ];
    for (const [label, before, after] of mutations) {
      assert.ok(validCi.includes(before), `regression mutation did not match: ${label}`);
      writeFileSync(join(okRoot, ".github/workflows/ci.yml"), validCi.replace(before, after));
      assert.equal(checkCiWorkflows(okRoot).ok, false, label);
    }

    const nativeEvidenceCommands = [
      "cargo test -p crossagents-mock-agent --test approval_lifecycle --locked",
      "cargo test -p crossagents-mock-agent --test host_commit_evidence --locked",
      "cargo test -p crossagents-drivers --lib --locked host::wire::tests::frames_round_trip -- --exact",
      "cargo test -p crossagents-drivers --lib --locked host::client::tests::storage_failure_never_acknowledges_a_source_frame -- --exact",
      "cargo test -p crossagents-drivers --lib --locked host::serve::tests::replays_what_was_not_acknowledged -- --exact",
      "cargo test -p crossagents-drivers --lib --locked host::serve::tests::retained_window_reports_evicted_unacknowledged_frames -- --exact",
      "cargo test -p crossagents-mock-agent --test mcp_execution_evidence --locked",
      "cargo test -p crossagents-mock-agent --test landing --locked",
      "cargo test -p crossagents-orchestrator --lib --locked tests_verification::tests_finish::",
      "cargo test -p crossagents-store-sqlite --lib --locked tests::notices::approval_receipt_is_single_settlement_with_independent_delivery -- --exact",
    ];
    const runLine = cmd => cmd.endsWith("::") ? `run: |\n          ${cmd}` : `run: ${cmd}`;
    for (const cmd of nativeEvidenceCommands) {
      const step = `if: \${{ !cancelled() }}\n        shell: bash\n        ${runLine(cmd)}`;
      assert.ok(validCi.includes(step), `missing independent native evidence step: ${cmd}`);
      for (const replacement of [
        step.replace(runLine(cmd), "run: echo skipped"),
        step.replace(runLine(cmd), `# run: ${cmd}`),
        step.replace("!cancelled()", "!cancelled() && runner.os != 'Windows'"),
        step.replace("!cancelled()", "success()"),
        step.replace(cmd, cmd.endsWith("--exact") ? cmd.replace(" -- --exact", "") : `${cmd} nonexistent_test`),
        step.replace(cmd, cmd.endsWith("--exact") ? cmd.replace(" -- --exact", "_renamed -- --exact") : `${cmd} -- --ignored`),
      ]) {
        writeFileSync(join(okRoot, ".github/workflows/ci.yml"), validCi.replace(step, replacement));
        assert.ok(checkCiWorkflows(okRoot).failures.some(failure => failure.includes(cmd)), `undetected native evidence mutation: ${replacement}`);
      }
    }
    for (const [first, second] of [nativeEvidenceCommands.slice(0, 2), nativeEvidenceCommands.slice(-4, -2), nativeEvidenceCommands.slice(-2)]) {
      const combined = validCi.replace(runLine(second), "run: echo skipped")
        .replace(runLine(first), `run: |\n          ${first}\n          ${second}`);
      writeFileSync(join(okRoot, ".github/workflows/ci.yml"), combined);
      assert.ok(checkCiWorkflows(okRoot).failures.some(failure => failure.includes(second)));
    }
  } finally {
    rmSync(okRoot, { recursive: true, force: true });
  }
});

test("Axis8 preserves the native approval and host evidence targets and exact test declarations", () => {
  const targets = ["crates/mock-agent/tests/approval_lifecycle.rs", "crates/mock-agent/tests/host_commit_evidence.rs"];
  const cases = [
    ["crates/drivers/src/host/wire.rs", "frames_round_trip"],
    ["crates/drivers/src/host/client.rs", "storage_failure_never_acknowledges_a_source_frame"],
    ["crates/drivers/src/host/serve/tests.rs", "replays_what_was_not_acknowledged"],
    ["crates/drivers/src/host/serve/tests.rs", "retained_window_reports_evicted_unacknowledged_frames"],
  ];
  const files = Object.fromEntries([...targets, ...new Set(cases.map(([file]) => file))].map(file => [file, readFileSync(new URL(`../../${file}`, import.meta.url), "utf8")]));
  const root = makeTempRepo(files);
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Native host evidence:"));
  try {
    assert.deepEqual(failures(), []);
    for (const file of targets) {
      const missing = `Baseline test pyramid: required test file missing '${file}'`;
      assert.ok(!checkAxis8(root).failures.includes(missing));
      rmSync(join(root, file));
      assert.ok(checkAxis8(root).failures.includes(missing));
      writeFileSync(join(root, file), files[file]);
    }
    for (const [file, name] of cases) {
      const declaration = files[file].match(new RegExp(`^\\s*#\\[(?:tokio::)?test\\]\\s*(?:async )?fn ${name}\\(`, "m"))?.[0];
      assert.ok(declaration, `missing actual test ${name}`);
      for (const replacement of [
        declaration.replace(name, `${name}_renamed`),
        declaration.replace(/#\[(?:tokio::)?test\]/, ""),
        `/* ${declaration} */`,
      ]) {
        writeFileSync(join(root, file), files[file].replace(declaration, replacement));
        assert.ok(failures().some(failure => failure.includes(name)), `undetected declaration mutation: ${replacement}`);
      }
      writeFileSync(join(root, file), files[file]);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 preserves native MCP, landing, round finish and SQLite settlement coverage", () => {
  const cases = [
    ["crates/mock-agent/tests/mcp_execution_evidence.rs", "one_mutation_one_durable_receipt_across_rpc_and_http_replay_and_restart"],
    ["crates/mock-agent/tests/mcp_execution_evidence.rs", "killing_stdio_caller_does_not_cancel_a_detached_browser_result"],
    ["crates/mock-agent/tests/landing.rs", "merged_tasks_with_a_reverted_net_diff_have_no_pending_delivery"],
    ["crates/mock-agent/tests/landing.rs", "failed_round_with_work_has_a_durable_pending_clock_and_can_land"],
    ["crates/mock-agent/tests/landing.rs", "checks_on_an_old_sha_do_not_fail_or_verify_new_round_content"],
    ["crates/mock-agent/tests/landing.rs", "plan_pending_clock_is_from_submission_and_survives_restart_and_metadata"],
    ["crates/mock-agent/tests/landing.rs", "successful_checks_are_bound_to_their_input_sha_not_the_later_merge"],
    ["crates/orchestrator/src/tests_verification/tests_finish.rs", "round_outcomes_keep_delivery_task_and_check_states_distinct"],
    ["crates/orchestrator/src/tests_verification/tests_finish.rs", "explicit_wait_survives_idle_and_clock_ticks_until_resumed"],
    ["crates/orchestrator/src/tests_verification/tests_finish.rs", "an_open_pr_receipt_is_not_a_local_merge_or_a_current_verified_version"],
    ["crates/store-sqlite/src/tests/notices.rs", "approval_receipt_is_single_settlement_with_independent_delivery"],
  ];
  const modules = [
    ["crates/orchestrator/src/lib.rs", "tests_verification"],
    ["crates/orchestrator/src/tests_verification/mod.rs", "tests_finish"],
    ["crates/store-sqlite/src/lib.rs", "tests"],
    ["crates/store-sqlite/src/tests/mod.rs", "notices"],
  ];
  const targets = [...new Set(cases.map(([file]) => file))];
  const files = Object.fromEntries([...targets, ...modules.map(([file]) => file)].map(file => [file, readFileSync(new URL(`../../${file}`, import.meta.url), "utf8")]));
  const root = makeTempRepo(files);
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Native execution evidence:"));
  try {
    assert.deepEqual(failures(), []);
    for (const file of targets) {
      const missing = `Baseline test pyramid: required test file missing '${file}'`;
      assert.ok(!checkAxis8(root).failures.includes(missing));
      rmSync(join(root, file));
      assert.ok(checkAxis8(root).failures.includes(missing));
      writeFileSync(join(root, file), files[file]);
    }
    for (const [file, name] of cases) {
      const declaration = files[file].match(new RegExp(`^\\s*#\\[(?:tokio::)?test\\]\\s*(?:async )?fn ${name}\\(`, "m"))?.[0];
      assert.ok(declaration, `missing actual test ${name}`);
      for (const replacement of [
        declaration.replace(name, `${name}_renamed`),
        declaration.replace(/#\[(?:tokio::)?test\]/, ""),
        `/* ${declaration} */`,
      ]) {
        writeFileSync(join(root, file), files[file].replace(declaration, replacement));
        assert.ok(failures().some(failure => failure.includes(name)), `undetected declaration mutation: ${replacement}`);
      }
      writeFileSync(join(root, file), files[file]);
    }
    for (const [file, name] of modules) {
      const declaration = `mod ${name};`;
      assert.ok(files[file].includes(declaration));
      writeFileSync(join(root, file), files[file].replace(declaration, `// ${declaration}`));
      assert.ok(failures().includes(`Native execution evidence: ${file} must declare module ${name}`));
      writeFileSync(join(root, file), files[file]);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 requires each queue lifecycle scenario to invoke the real regression with its own viewport and bundle", () => {
  const runner = "apps/gui/scripts/e2e-real-hub.mjs";
  const queue = "apps/gui/scripts/e2e-real-hub/queue-lifecycle.mjs";
  const source = readFileSync(new URL(`../../${runner}`, import.meta.url), "utf8");
  const root = makeTempRepo({ [runner]: source, [queue]: readFileSync(new URL(`../../${queue}`, import.meta.url), "utf8") });
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Queue lifecycle E2E:"));
  try {
    assert.deepEqual(failures(), []);
    for (const [before, after] of [
      ['import { runQueueLifecycle } from "./e2e-real-hub/queue-lifecycle.mjs";', ''],
      ['runQueueLifecycle(binPath, { width: 1280, web: false, startHub })', 'Promise.resolve()'],
      ['runQueueLifecycle(binPath, { width: 390, web: false, startHub })', 'runQueueLifecycle(binPath, { width: 1280, web: false, startHub })'],
      ['runQueueLifecycle(binPath, { width: 390, web: true, startHub })', 'runQueueLifecycle(binPath, { width: 390, web: false, startHub })'],
      ['"queue-web": { bundle: "web"', '"queue-web": { bundle: "gui"'],
      ['await scenario.runWithBinary(binPath, startHub);', '// await scenario.runWithBinary(binPath, startHub);'],
      ['90_000);', '120_000);'],
    ]) {
      assert.ok(source.includes(before), `regression mutation did not match: ${before}`);
      writeFileSync(join(root, runner), source.replace(before, after));
      assert.ok(failures().length, `Axis8 missed: ${after}`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 requires real verification outcome wiring", () => {
  const runner = "apps/gui/scripts/e2e-real-hub.mjs";
  const source = readFileSync(new URL(`../../${runner}`, import.meta.url), "utf8");
  const root = makeTempRepo({ [runner]: source });
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Verification outcome E2E:"));
  try {
    assert.deepEqual(failures(), []);
    for (const line of [
      'import { runVerificationOutcome } from "./e2e-real-hub/verification-outcome.mjs";',
      '"verification-outcome": { bundle: "gui", runWithBinary: (binPath, startHub) => runVerificationOutcome(binPath, startHub) },',
    ]) {
      assert.ok(source.includes(line));
      writeFileSync(join(root, runner), source.replace(line, ""));
      assert.ok(failures().length, `Axis8 missed: ${line}`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 requires approval evidence scenarios and real persisted receipt regressions", () => {
  const runner = "apps/gui/scripts/e2e-real-hub.mjs";
  const chrome = "apps/gui/scripts/e2e-real-hub/chrome-tests.mjs";
  const fixture = "apps/gui/scripts/e2e-real-hub/approval-evidence.mjs";
  const files = Object.fromEntries([runner, chrome, fixture].map(file => [file, readFileSync(new URL(`../../${file}`, import.meta.url), "utf8")]));
  const root = makeTempRepo(files);
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Approval evidence E2E:"));
  try {
    assert.deepEqual(failures(), []);
    for (const [file, before, after] of [
      [runner, 'import { runApprovalEvidence } from "./e2e-real-hub/approval-evidence.mjs";', ""],
      [runner, 'runApprovalEvidence(binPath, startHub) },', "Promise.resolve() },"],
      [runner, 'runApprovalEvidence(binPath, startHub, { width: 390 })', 'runApprovalEvidence(binPath, startHub)'],
      [runner, 'runApprovalEvidence(binPath, startHub, { width: 390, web: true })', 'runApprovalEvidence(binPath, startHub, { width: 390 })'],
      [chrome, 'import { createApprovalEvidenceFixture, verifyApprovalEvidence } from "./approval-evidence.mjs";', ""],
      [chrome, "const approvalFixture = await createApprovalEvidenceFixture(hub, agent.cwd);", "const approvalFixture = {};"],
      [chrome, "await verifyApprovalEvidence(page, hub, approvalFixture, consoleErrors);", ""],
      [chrome, "await verifyApprovalEvidence(phone, hub, approvalFixture, mobileErrors, true);", "await verifyApprovalEvidence(phone, hub, approvalFixture, mobileErrors);"],
    ]) {
      assert.ok(files[file].includes(before), `mutation did not match: ${before}`);
      writeFileSync(join(root, file), files[file].replace(before, after));
      assert.ok(failures().length, `approval guard missed: ${after}`);
      writeFileSync(join(root, file), files[file]);
    }
    rmSync(join(root, fixture));
    assert.ok(checkAxis8(root).failures.includes(`Baseline test pyramid: required test file missing '${fixture}'`));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 requires the workspace identity regression in every real browser entry", () => {
  const chrome = "apps/gui/scripts/e2e-real-hub/chrome-tests.mjs";
  const web = "apps/gui/scripts/e2e-real-hub/web-tests.mjs";
  const files = {
    [chrome]: readFileSync(new URL(`../../${chrome}`, import.meta.url), "utf8"),
    [web]: readFileSync(new URL(`../../${web}`, import.meta.url), "utf8"),
  };
  const root = makeTempRepo(files);
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Workspace label E2E:"));
  try {
    assert.deepEqual(failures(), []);
    for (const [file, entry, call] of [
      [chrome, "runWideChromeDom", "await verifyWorkspaceLabel(page, hub, consoleErrors);"],
      [chrome, "runNarrowChromeDom", "await verifyWorkspaceLabel(phone, hub, mobileErrors);"],
      [web, "verifyWebClient", "await verifyWorkspaceLabel(page, hub, consoleErrors);"],
    ]) {
      assert.ok(files[file].includes(call), `missing regression call in ${entry}`);
      for (const replacement of ["", `// ${call}`, call.replace("await ", "")]) {
        writeFileSync(join(root, file), files[file].replace(call, replacement));
        assert.deepEqual(failures(), [`Workspace label E2E: ${entry} must await verifyWorkspaceLabel`]);
      }
      writeFileSync(join(root, file), files[file]);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 requires the shared overlay regression in every real browser entry", () => {
  const chrome = "apps/gui/scripts/e2e-real-hub/chrome-tests.mjs";
  const web = "apps/gui/scripts/e2e-real-hub/web-tests.mjs";
  const files = {
    [chrome]: readFileSync(new URL(`../../${chrome}`, import.meta.url), "utf8"),
    [web]: readFileSync(new URL(`../../${web}`, import.meta.url), "utf8"),
  };
  const root = makeTempRepo(files);
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Overlay contract E2E:"));
  try {
    assert.deepEqual(failures(), []);
    for (const [file, entry, call] of [
      [chrome, "runWideChromeDom", "await verifyOverlayContract(page, false, consoleErrors, workContext);"],
      [chrome, "runNarrowChromeDom", "await verifyOverlayContract(phone, true, mobileErrors, workContext);"],
      [web, "verifyWebClient", "await verifyOverlayContract(page, true, consoleErrors, workContext);"],
    ]) {
      assert.ok(files[file].includes(call), `missing regression call in ${entry}`);
      for (const replacement of [
        "",
        `// ${call}`,
        call.replace("await ", ""),
        call.replace(/, (true|false),/, (_, mobile) => mobile === "true" ? ", false," : ", true,"),
        call.replace(", workContext", ""),
      ]) {
        writeFileSync(join(root, file), files[file].replace(call, replacement));
        assert.deepEqual(failures(), [`Overlay contract E2E: ${entry} must await verifyOverlayContract with its browser and work fixture`]);
      }
      writeFileSync(join(root, file), files[file]);
    }
    for (const file of [chrome, web]) {
      const importLine = 'import { verifyOverlayContract } from "./overlay-contract.mjs";';
      assert.ok(files[file].includes(importLine));
      writeFileSync(join(root, file), files[file].replace(importLine, `// ${importLine}`));
      assert.deepEqual(failures(), [`Overlay contract E2E: ${file.split("/").at(-1)} must import verifyOverlayContract`]);
      writeFileSync(join(root, file), files[file]);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 requires the real shared detail fixture and regression in every browser entry", () => {
  const chrome = "apps/gui/scripts/e2e-real-hub/chrome-tests.mjs";
  const web = "apps/gui/scripts/e2e-real-hub/web-tests.mjs";
  const detail = "apps/gui/scripts/e2e-real-hub/detail-interaction.mjs";
  const files = Object.fromEntries([chrome, web, detail].map(file => [file, readFileSync(new URL(`../../${file}`, import.meta.url), "utf8")]));
  const root = makeTempRepo(files);
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Detail interaction E2E:"));
  const fixture = "const detailFixture = await createDetailInteractionFixture(hub, agent.cwd);";
  const importLine = 'import { createDetailInteractionFixture, verifyDetailInteraction } from "./detail-interaction.mjs";';
  try {
    assert.deepEqual(failures(), []);
    for (const [file, entry, browser, mobile, errors] of [
      [chrome, "runWideChromeDom", "page", false, "consoleErrors"],
      [chrome, "runNarrowChromeDom", "phone", true, "mobileErrors"],
      [web, "verifyWebClient", "page", true, "consoleErrors"],
    ]) {
      const call = `await verifyDetailInteraction(${browser}, detailFixture, ${mobile}, ${errors});`;
      const source = files[file];
      const entryStart = source.indexOf(`export async function ${entry}(`);
      assert.ok(entryStart >= 0, `missing browser entry ${entry}`);
      for (const [before, after] of [
        [fixture, ""],
        [fixture, `// ${fixture}`],
        [fixture, fixture.replace("await ", "")],
        [fixture, fixture.replace("hub, agent.cwd", "hub, undefined")],
        [fixture, fixture.replace("hub, agent.cwd", "mockHub, agent.cwd")],
        [fixture, "const detailFixture = {};"],
        [call, ""],
        [call, `/* ${call} */`],
        [call, call.replace("await ", "")],
        [call, call.replace("detailFixture", "workContext")],
        [call, call.replace(`${mobile}`, `${!mobile}`)],
        [call, call.replace(browser, "otherPage")],
        [call, call.replace(errors, "[]")],
        [call, `${call}\n      ${call}`],
      ]) {
        const offset = source.indexOf(before, entryStart);
        assert.ok(offset >= 0, `missing regression line in ${entry}: ${before}`);
        writeFileSync(join(root, file), source.slice(0, offset) + after + source.slice(offset + before.length));
        assert.ok(failures().some(failure => failure.includes(entry)), `Axis8 missed ${entry}: ${after}`);
      }
      writeFileSync(join(root, file), source);
    }
    for (const file of [chrome, web]) {
      assert.ok(files[file].includes(importLine));
      for (const replacement of [
        `// ${importLine}`,
        importLine.replace("./detail-interaction.mjs", "./fake-detail.mjs"),
        importLine.replace("createDetailInteractionFixture, ", ""),
        importLine.replace(", verifyDetailInteraction", ""),
      ]) {
        writeFileSync(join(root, file), files[file].replace(importLine, replacement));
        assert.deepEqual(failures(), [`Detail interaction E2E: ${file.split("/").at(-1)} must import createDetailInteractionFixture and verifyDetailInteraction`]);
      }
      writeFileSync(join(root, file), files[file]);
    }
    rmSync(join(root, detail));
    assert.ok(checkAxis8(root).failures.includes(`Baseline test pyramid: required test file missing '${detail}'`));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 requires the real tool evidence fixture and regression in every browser entry", () => {
  const chrome = "apps/gui/scripts/e2e-real-hub/chrome-tests.mjs";
  const web = "apps/gui/scripts/e2e-real-hub/web-tests.mjs";
  const tool = "apps/gui/scripts/e2e-real-hub/tool-evidence.mjs";
  const files = Object.fromEntries([chrome, web, tool].map(file => [file, readFileSync(new URL(`../../${file}`, import.meta.url), "utf8")]));
  const root = makeTempRepo(files);
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Tool evidence E2E:"));
  const fixture = "const toolFixture = await createToolEvidenceFixture(hub, agent.cwd);";
  const importLine = 'import { createToolEvidenceFixture, verifyToolEvidence } from "./tool-evidence.mjs";';
  try {
    assert.deepEqual(failures(), []);
    for (const [file, entry, browser, errors] of [
      [chrome, "runWideChromeDom", "page", "consoleErrors"],
      [chrome, "runNarrowChromeDom", "phone", "mobileErrors"],
      [web, "verifyWebClient", "page", "consoleErrors"],
    ]) {
      const call = `await verifyToolEvidence(${browser}, toolFixture, ${errors});`;
      const source = files[file];
      const entryStart = source.indexOf(`export async function ${entry}(`);
      assert.ok(entryStart >= 0, `missing browser entry ${entry}`);
      for (const [before, after] of [
        [fixture, ""],
        [fixture, `// ${fixture}`],
        [fixture, fixture.replace("await ", "")],
        [fixture, fixture.replace("hub, agent.cwd", "hub, undefined")],
        [fixture, fixture.replace("hub, agent.cwd", "mockHub, agent.cwd")],
        [fixture, "const toolFixture = {};"],
        [fixture, `${fixture}\n  ${fixture}`],
        [call, ""],
        [call, `/* ${call} */`],
        [call, call.replace("await ", "")],
        [call, call.replace("toolFixture", "detailFixture")],
        [call, call.replace(browser, "otherPage")],
        [call, call.replace(errors, "[]")],
        [call, `${call}\n      ${call}`],
      ]) {
        const offset = source.indexOf(before, entryStart);
        assert.ok(offset >= 0, `missing regression line in ${entry}: ${before}`);
        writeFileSync(join(root, file), source.slice(0, offset) + after + source.slice(offset + before.length));
        assert.ok(failures().some(failure => failure.includes(entry)), `Axis8 missed ${entry}: ${after}`);
      }
      writeFileSync(join(root, file), source);
    }
    for (const file of [chrome, web]) {
      assert.ok(files[file].includes(importLine));
      for (const replacement of [
        `// ${importLine}`,
        importLine.replace("./tool-evidence.mjs", "./fake-tool.mjs"),
        importLine.replace("createToolEvidenceFixture, ", ""),
        importLine.replace(", verifyToolEvidence", ""),
      ]) {
        writeFileSync(join(root, file), files[file].replace(importLine, replacement));
        assert.deepEqual(failures(), [`Tool evidence E2E: ${file.split("/").at(-1)} must import createToolEvidenceFixture and verifyToolEvidence`]);
      }
      writeFileSync(join(root, file), files[file]);
    }
    rmSync(join(root, tool));
    assert.ok(checkAxis8(root).failures.includes(`Baseline test pyramid: required test file missing '${tool}'`));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 preserves the shared title editor regression through all three work-context callers", () => {
  const chrome = "apps/gui/scripts/e2e-real-hub/chrome-tests.mjs";
  const web = "apps/gui/scripts/e2e-real-hub/web-tests.mjs";
  const work = "apps/gui/scripts/e2e-real-hub/work-context.mjs";
  const title = "apps/gui/scripts/e2e-real-hub/title-editor.mjs";
  const files = Object.fromEntries([chrome, web, work, title].map(file => [file, readFileSync(new URL(`../../${file}`, import.meta.url), "utf8")]));
  const root = makeTempRepo(files);
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Title editor E2E:"));
  try {
    assert.deepEqual(failures(), []);
    for (const [file, entry, call] of [
      [chrome, "runWideChromeDom", "await verifyWorkContext(page, workContext, agent, false, consoleErrors);"],
      [chrome, "runNarrowChromeDom", "await verifyWorkContext(phone, workContext, agent, true, mobileErrors);"],
      [web, "verifyWebClient", "await verifyWorkContext(page, workContext, agent, true, consoleErrors);"],
    ]) {
      const fixture = "const workContext = await createWorkContext(hub);";
      const source = files[file];
      const entryStart = source.indexOf(`export async function ${entry}(`);
      assert.ok(entryStart >= 0);
      for (const [before, after] of [
        [fixture, fixture.replace("await ", "")],
        [call, `// ${call}`],
        [call, call.replace("await ", "")],
        [call, call.replace(/, (true|false),/, (_, narrow) => narrow === "true" ? ", false," : ", true,")],
        [call, call.replace("workContext", "{}")],
        [call, call.replace(", agent,", ", undefined,")],
      ]) {
        const offset = source.indexOf(before, entryStart);
        assert.ok(offset >= 0);
        writeFileSync(join(root, file), source.slice(0, offset) + after + source.slice(offset + before.length));
        assert.ok(failures().some(failure => failure.includes(entry)), `Axis8 missed ${entry}: ${after}`);
      }
      writeFileSync(join(root, file), source);
    }
    for (const [file, importLine] of [
      [chrome, 'import { createWorkContext, verifyConversationActivity, verifyWorkContext } from "./work-context.mjs";'],
      [web, 'import { createWorkContext, verifyWorkContext } from "./work-context.mjs";'],
    ]) {
      assert.ok(files[file].includes(importLine));
      writeFileSync(join(root, file), files[file].replace(importLine, `// ${importLine}`));
      assert.deepEqual(failures(), [`Title editor E2E: ${file.split("/").at(-1)} must import createWorkContext and verifyWorkContext`]);
      writeFileSync(join(root, file), files[file]);
    }
    const call = "await verifyTitleEditor(page, fixture, solo, narrow, consoleErrors);";
    const importLine = 'import { verifyTitleEditor } from "./title-editor.mjs";';
    for (const [before, after] of [
      [importLine, `// ${importLine}`],
      [importLine, importLine.replace("./title-editor.mjs", "./other-title.mjs")],
      [call, ""],
      [call, `// ${call}`],
      [call, call.replace("await ", "")],
      [call, call.replace("narrow", "false")],
      [call, call.replace("fixture", "{}")],
      [call, `${call}\n  ${call}`],
    ]) {
      assert.ok(files[work].includes(before));
      writeFileSync(join(root, work), files[work].replace(before, after));
      assert.ok(failures().length, `Axis8 missed the shared title contract: ${after}`);
    }
    writeFileSync(join(root, work), files[work]);
    rmSync(join(root, title));
    assert.ok(checkAxis8(root).failures.includes(`Baseline test pyramid: required test file missing '${title}'`));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("Axis8 rejects geometry checks against the deleted session rail", () => {
  const chrome = "apps/gui/scripts/e2e-real-hub/chrome-tests.mjs";
  const source = readFileSync(new URL(`../../${chrome}`, import.meta.url), "utf8");
  const root = makeTempRepo({ [chrome]: source });
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Tool column E2E:"));
  try {
    assert.deepEqual(failures(), []);
    writeFileSync(join(root, chrome), `${source}\nconst rail = document.querySelector(".pane .rail");\n`);
    assert.deepEqual(failures(), ["Tool column E2E: obsolete session rail selector must be removed"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("host layout rejects resurrected native shell and generated WASM paths", () => {
  const root = makeTempRepo({
    "apps/android/src-tauri/Cargo.toml": "",
    "apps/gui/src-tauri/Cargo.toml": "",
    "apps/gui/src/remote/wasm-pkg/legacy.js": "",
  });
  try {
    const result = checkHostLayout(root);
    for (const rel of ["apps/android", "apps/gui/src-tauri", "apps/gui/src/remote/wasm-pkg"]) {
      assert.ok(result.failures.some((failure) => failure.includes(`obsolete path '${rel}'`)));
    }
    assert.ok(result.failures.some((failure) => failure.includes("apps/desktop/src-tauri/Cargo.toml")));
    assert.ok(result.failures.some((failure) => failure.includes("crates/link-wasm/Cargo.toml")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
