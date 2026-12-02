import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { checkHubPubLeaks, checkOrchPubLeaks } from "./axis1-boundaries.mjs";
import { countTsAnyEscapeHatches } from "./axis3-parity.mjs";
import { checkRustProdExpects, checkRustProdUnwraps } from "./axis4-runtime.mjs";
import { checkAxis6, checkLegacyTerminology } from "./axis5-8-guards.mjs";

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
    "apps/gui/src-tauri/src/main.rs": `
      fn main() {
        let _ = Some(3).expect("init");
      }
    `,
  });

  try {
    const reportOnly = checkRustProdExpects(root, {});
    assert.equal(reportOnly.ok, true);
    assert.equal(reportOnly.expectSummary["crates/drivers/src"], 1);
    assert.equal(reportOnly.expectSummary["apps/gui/src-tauri/src"], 1);

    const enforced = checkRustProdExpects(root, {
      axis4: {
        rustProdExpects: {
          "crates/drivers/src": 0,
          "apps/gui/src-tauri/src": 0,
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

test("checkOrchPubLeaks counts bare pub items in crates/orchestrator/src and enforces ratchet when set", () => {
  const root = makeTempRepo({
    "crates/orchestrator/src/engine/mod.rs": `
      // pub fn commented() {}
      pub fn leaked_fn() {}
      pub struct LeakedStruct;
      pub(crate) fn scoped() {}
      #[cfg(test)]
      mod tests {
        pub fn test_helper() {}
      }
    `,
  });
  try {
    const reportOnly = checkOrchPubLeaks(root, {});
    assert.equal(reportOnly.ok, true);
    assert.equal(reportOnly.count, 2);

    const enforced = checkOrchPubLeaks(root, { axis1: { orchPubLeaks: 0 } });
    assert.equal(enforced.ok, false);
    assert.equal(enforced.failures.length, 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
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
    "apps/android/android-src/KeepAliveService.kt": `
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
