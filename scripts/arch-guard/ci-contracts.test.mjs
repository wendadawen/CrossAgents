import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { checkAxis8, checkCiWorkflows } from "./axis5-8-guards.mjs";

function makeTempRepo(files) {
  const root = mkdtempSync(join(tmpdir(), "arch-guard-unit-"));
  for (const [rel, content] of Object.entries(files)) {
    const abs = join(root, rel);
    mkdirSync(join(abs, ".."), { recursive: true });
    writeFileSync(abs, content, "utf8");
  }
  return root;
}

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
      ["Linux protocol fixture build removed", "run: cargo build -p crossagents-cli -p crossagents-mock-agent --locked", "run: echo skipped"],
      ["native host process fixture build removed", "shell: bash\n        run: cargo build -p crossagents-cli -p crossagents-mock-agent --locked", "shell: bash\n        run: echo skipped"],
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
      ["GUI Rust setup removed", "          rustup install\n          cargo --version", "          echo skipped"],
      ["GUI Rust setup ignores the repository toolchain", "          rustup install\n          cargo --version", "          rustup install stable\n          cargo --version"],
      ["GUI Rust setup masked by typecheck failure", "id: gui-rust-toolchain\n        if: ${{ !cancelled() }}", "id: gui-rust-toolchain\n        if: success()"],
      ["GUI unit tests start before successful Rust setup", " && steps.gui-rust-toolchain.outcome == 'success'", ""],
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
    const guiRustStep = "      - name: Setup Rust toolchain for GUI tests\n        id: gui-rust-toolchain\n        if: ${{ !cancelled() }}\n        run: |\n          rustup install\n          cargo --version\n";
    const guiUnitStep = "      - name: GUI unit and remote tests\n        if: ${{ !cancelled() && steps.npm.outcome == 'success' && steps.gui-rust-toolchain.outcome == 'success' }}\n        run: npm --prefix apps/gui test\n";
    assert.ok(validCi.includes(guiRustStep + guiUnitStep));
    writeFileSync(join(okRoot, ".github/workflows/ci.yml"), validCi.replace(guiRustStep + guiUnitStep, guiUnitStep + guiRustStep));
    assert.ok(checkCiWorkflows(okRoot).failures.some(failure => failure.includes("GUI Rust toolchain")));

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
      "cargo test -p crossagents-store-sqlite --lib --locked tests::host_receipts::sqlite_receipts_are_contiguous_durable_and_scoped_to_a_physical_epoch -- --exact",
      "cargo test -p crossagents-drivers --test host_receipt_process --locked",
      "cargo test -p crossagents-hub --test api --locked work_admission::staged_team_session_is_not_another_kind_of_solo_chat -- --exact",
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
    const nativeSteps = validCi.split("\n  tauri-desktop-native:\n")[1].split("\n  gui:\n")[0].split(/(?=^      - )/m);
    const evidenceStep = cmd => {
      const step = nativeSteps.find(candidate => candidate.includes(`\n        ${runLine(cmd)}\n`));
      assert.ok(step, `missing native step for merge mutation: ${cmd}`);
      return step;
    };
    for (const pair of [nativeEvidenceCommands.slice(0, 2), nativeEvidenceCommands.slice(6, 8), nativeEvidenceCommands.slice(8, 10), nativeEvidenceCommands.slice(-2)]) {
      for (const [first, second] of [pair, [...pair].reverse()]) {
        const firstStep = evidenceStep(first);
        const secondStep = evidenceStep(second);
        const combinedStep = firstStep.replace(runLine(first), `run: |\n          ${first}\n          ${second}`);
        for (const removedStep of [secondStep.replace(runLine(second), "run: echo skipped"), ""]) {
          const combined = validCi.replace(firstStep, combinedStep).replace(secondStep, removedStep);
          assert.notEqual(combined, validCi, `merge mutation must change ${first} and ${second}`);
          writeFileSync(join(okRoot, ".github/workflows/ci.yml"), combined);
          const res = checkCiWorkflows(okRoot);
          for (const cmd of [first, second]) {
            assert.ok(res.failures.some(failure => failure.includes(cmd)), `undetected merged native command: ${cmd}\n${res.failures.join("\n")}`);
          }
        }
      }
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
    ["crates/store-sqlite/src/tests/host_receipts.rs", "sqlite_receipts_are_contiguous_durable_and_scoped_to_a_physical_epoch"],
    ["crates/drivers/tests/host_receipt_process.rs", "real_host_does_not_ack_a_failed_sqlite_receipt"],
    ["crates/hub/tests/api/work_admission.rs", "staged_team_session_is_not_another_kind_of_solo_chat"],
  ];
  const modules = [
    ["crates/orchestrator/src/lib.rs", "tests_verification"],
    ["crates/orchestrator/src/tests_verification/mod.rs", "tests_finish"],
    ["crates/store-sqlite/src/lib.rs", "tests"],
    ["crates/store-sqlite/src/tests/mod.rs", "notices"],
    ["crates/store-sqlite/src/tests/mod.rs", "host_receipts"],
    ["crates/hub/tests/api.rs", "work_admission"],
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

test("Axis8 retains the real ACP and Codex driver-process declarations", () => {
  const files = ["crates/drivers/tests/acp_process.rs", "crates/drivers/tests/codex_process.rs"];
  const sources = Object.fromEntries(files.map(file => [file, readFileSync(new URL(`../../${file}`, import.meta.url), "utf8")]));
  const root = makeTempRepo(sources);
  const failures = () => checkAxis8(root).failures.filter(failure => failure.startsWith("Driver process evidence:"));
  try {
    assert.deepEqual(failures(), []);
    for (const file of files) {
      for (const declaration of sources[file].matchAll(/^#\[tokio::test\]\s*async fn (\w+)\(/gm)) {
        const [source, name] = declaration;
        writeFileSync(join(root, file), sources[file].replace(source, source.replace("#[tokio::test]", "#[tokio::test]\n#[ignore]")));
        assert.ok(failures().some(failure => failure.includes(name)), `undetected ignored process case: ${name}`);
      }
      writeFileSync(join(root, file), sources[file]);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
