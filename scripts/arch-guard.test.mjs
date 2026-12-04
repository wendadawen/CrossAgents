import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { DEFAULT_ROOT, walkFiles } from "./arch-guard/common.mjs";
import {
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
  runArchGuard,
  rustProdCode,
} from "./arch-guard.mjs";

test("retired agent has no remaining integration and built-in registration matches wire drivers", () => {
  const read = (file) => readFileSync(join(DEFAULT_ROOT, file), "utf8");
  const retired = /qoder/i;
  const codeFile = /\.(rs|ts|tsx|toml|md|mjs|js|json|yaml|yml|css)$/;
  const files = ["README.md", "crossagents.toml", "Cargo.toml", ...["apps", "crates", "docs", "packages", ".github", ".cargo", "scripts"].flatMap((dir) =>
    walkFiles(DEFAULT_ROOT, dir, (file) => retired.test(file) || codeFile.test(file))
  )].filter((file) => file !== "scripts/arch-guard.test.mjs");
  assert.deepEqual(files.filter((file) => retired.test(file) || retired.test(read(file))), [], "retired agent references");
  const names = ["antigravity", "claude", "codebuddy", "codex", "cursor"];
  const manifests = walkFiles(DEFAULT_ROOT, "crates/plugins/agents", (file) => file.endsWith(".toml"));
  assert.deepEqual(manifests.map((file) => file.split("/").pop().replace(/\.toml$/, "")), names);
  const builtins = read("crates/plugins/src/builtin.rs");
  assert.deepEqual([...builtins.matchAll(/\("([a-z]+)", include_str!\("\.\.\/agents\/\1\.toml"\)\)/g)].map((m) => m[1]).sort(), names);
  for (const file of manifests) {
    const name = file.split("/").pop().replace(/\.toml$/, "");
    assert.match(read(file), new RegExp(`^name = "${name}"$`, "m"));
    assert.match(read(file), new RegExp(`^driver = "${name}-native"$`, "m"));
  }
  const accountModules = walkFiles(DEFAULT_ROOT, "crates/plugins/src", (file) => /\w+_account\.rs$/.test(file));
  assert.deepEqual(accountModules.map((file) => file.split("/").pop().replace(/_account\.rs$/, "")), names);
  const hub = read("crates/hub/src/lib.rs");
  const registeredAccounts = [...hub.matchAll(/use crossagents_plugins::(\w+)_account::\w+Accounts;/g)].map((m) => m[1]).sort();
  assert.deepEqual(registeredAccounts, names);
  const accounts = hub.match(/Accounts::new\(\s*bus\.clone\(\),\s*vec!\[([\s\S]*?)\]/)?.[1];
  assert.ok(accounts, "hub account registration");
  assert.deepEqual([...accounts.matchAll(/Arc::new\((\w+)/g)].map((m) => m[1].replace(/_accounts$|Accounts$/, "").toLowerCase()).sort(), names);
  const drivers = [...names.map((name) => `${name}-native`), "acp-generic"].sort();
  const rust = read("crates/core/src/driver/mod.rs").split("impl fmt::Display for DriverKind")[0];
  const bindings = read("packages/protocol/bindings/DriverKind.ts");
  const rustDrivers = [...rust.matchAll(/Self::(\w+) => "([a-z-]+)",/g)];
  assert.deepEqual(rustDrivers.map((m) => m[2]).sort(), drivers);
  const allDrivers = rust.match(/pub const ALL:[^=]+ = \[([\s\S]*?)\];/)?.[1];
  assert.ok(allDrivers, "DriverKind::ALL");
  assert.deepEqual([...allDrivers.matchAll(/Self::(\w+)/g)].map((m) => m[1]).sort(), rustDrivers.map((m) => m[1]).sort());
  assert.deepEqual([...bindings.matchAll(/"([a-z-]+)"/g)].map((m) => m[1]).sort(), drivers);
});

function makeTempRepo(files) {
  const root = mkdtempSync(join(tmpdir(), "arch-guard-test-"));
  for (const [rel, content] of Object.entries(files)) {
    const abs = join(root, rel);
    mkdirSync(join(abs, ".."), { recursive: true });
    writeFileSync(abs, content, "utf8");
  }
  return root;
}

test("checkTauriIpcContracts passes on the real repository", () => {
  const res = checkTauriIpcContracts();
  assert.equal(res.ok, true, `unexpected IPC violations:\n${res.failures.join("\n")}`);
  assert.ok(res.checkedCalls >= 50, `expected >= 50 checked IPC calls, got ${res.checkedCalls}`);
  assert.ok(res.counts.desktop.registered >= 40, "expected desktop commands registered");
  const android = readFileSync(join(DEFAULT_ROOT, "apps/mobile/src-tauri/src/lib.rs"), "utf8");
  const handler = android.match(/tauri::generate_handler!\s*\[([\s\S]*?)\]/);
  assert.ok(handler, "expected Android IPC handler registration");
  const commands = handler[1].split(",").map(entry => entry.trim()).filter(Boolean);
  assert.deepEqual(commands.sort(), [
    "link_connect",
    "link_decode_invite",
    "link_disconnect",
    "link_redeem_invite",
    "link_request",
    "link_subscribe_events",
    "link_unsubscribe_events",
    "media_save::media_save",
  ], "Android IPC must expose precisely the active transport and media commands");
});

test("checkTauriIpcContracts catches missing required param, unknown command, and unknown param", () => {
  const root = makeTempRepo({
    "apps/desktop/src-tauri/src/main.rs": `
      #[tauri::command]
      pub async fn connection_switch_host(
        app: AppHandle,
        window: Window,
        webview: Webview,
        state: State<'_, Remote>,
        host_id: String,
        optional_flag: Option<bool>,
      ) -> Result<(), String> { Ok(()) }

      fn main() {
        let _ = tauri::generate_handler![connection_switch_host];
      }
    `,
    "apps/gui/src/tauriBridge.ts": `
      export function install() {
        void switchConnection("connection_switch_host", { hostId: "h1" });
        void invoke("connection_switch_host", { hostId: "h1", extraBogus: true });
        void invoke("does_not_exist", {});
      }
    `,
    "apps/mobile/src-tauri/src/lib.rs": `
      #[tauri::command]
      async fn link_request(
        state: State<'_, LinkPool>,
        session_id: u64,
        method: String,
        path: String,
        body: Option<String>,
      ) -> Result<(), String> { Ok(()) }

      pub fn run() {
        tauri::Builder::default().invoke_handler(tauri::generate_handler![link_request]);
      }
    `,
    "apps/gui/src/remote/nativeBridge.ts": `
      export async function call(tauri: any) {
        // Missing required sessionId!
        return tauri.invoke("link_request", { method: "GET", path: "/v1/info" });
      }
    `,
    "apps/gui/src/platform/media.ts": `
      export async function save(core) {
        await core.invoke("media_save", { request: {} });
      }
    `,
  });

  try {
    const res = checkTauriIpcContracts(root);
    assert.equal(res.ok, false);
    assert.ok(
      res.failures.some((f) => f.includes("link_request") && f.includes("missing required param 'sessionId'")),
      `expected missing sessionId failure, got:\n${res.failures.join("\n")}`,
    );
    assert.ok(
      res.failures.some((f) => f.includes("does_not_exist") && f.includes("not registered")),
      `expected unknown command failure, got:\n${res.failures.join("\n")}`,
    );
    assert.ok(
      res.failures.some((f) => f.includes("connection_switch_host") && f.includes("unknown param 'extraBogus'")),
      `expected unknown param failure, got:\n${res.failures.join("\n")}`,
    );
    assert.ok(
      res.failures.some((f) => f.includes("platform/media.ts") && f.includes("media_save") && f.includes("not registered")),
      `expected missing media registration failure, got:\n${res.failures.join("\n")}`,
    );
    assert.equal(res.failures.length, 4, `expected exactly 4 failures, got:\n${res.failures.join("\n")}`);

    writeFileSync(join(root, "apps/mobile/src-tauri/src/lib.rs"), `
      #[tauri::command]
      async fn link_request(session_id: u64, method: String, path: String) -> Result<(), String> { Ok(()) }
      #[tauri::command]
      async fn media_save(request: SaveRequest) -> Result<(), String> { Ok(()) }
      fn run() { tauri::generate_handler![link_request, media_save]; }
    `);
    writeFileSync(join(root, "apps/gui/src/platform/media.ts"), `
      export async function save(core) {
        await core.invoke("media_save", { payload: {} });
      }
    `);
    const invalidMedia = checkTauriIpcContracts(root);
    assert.ok(invalidMedia.failures.some((f) => f.includes("media_save") && f.includes("missing required param 'request'")));
    assert.ok(invalidMedia.failures.some((f) => f.includes("media_save") && f.includes("unknown param 'payload'")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkUseSyncExternalStoreStability catches inline functions and allows stable subscribes", () => {
  const badArrow = `
    export function useBad() {
      return useSyncExternalStore((l) => {
        listeners.add(l);
        return () => listeners.delete(l);
      }, getSnap);
    }
  `;
  assert.equal(checkUseSyncExternalStoreStability(badArrow, "bad.ts").length, 1);

  const badGenericArrow = `
    const s = useSyncExternalStore<Snap>(l => subscribe(l), getSnap);
  `;
  assert.equal(checkUseSyncExternalStoreStability(badGenericArrow, "bad2.ts").length, 1);

  const badFnExpr = `
    const s = useSyncExternalStore(function(l) { return () => {}; }, getSnap);
  `;
  assert.equal(checkUseSyncExternalStoreStability(badFnExpr, "bad3.ts").length, 1);

  const goodStable = `
    // useSyncExternalStore((l) => {}, getSnap)
    const a = useSyncExternalStore(subscribe, () => snap);
    const b = useSyncExternalStore<Snap>(cache ? cache.subscribe : NOOP, () => snap);
    const c = useSyncExternalStore(subscribeMedia(query), () => matchMedia(query).matches);
  `;
  assert.deepEqual(checkUseSyncExternalStoreStability(goodStable, "good.ts"), []);
});

test("checkLegacyTerminology catches legacy strings/JSX while ignoring comments and Rust #[cfg(test)]", () => {
  const badTs = `
    // 旧中心注释应该被忽略
    /* 远端执行节点 块注释也应忽略 */
    export const label = "正在连接中心";
    export const jsx = <span>远端执行节点 · 0 在线</span>;
  `;
  const tsHits = checkLegacyTerminology(badTs, "bad.tsx", { isRust: false });
  assert.equal(tsHits.length, 2, `expected 2 hits, got: ${tsHits.join("; ")}`);

  const cleanTs = `
    // 旧中心迁移到主机术语
    /* 远端执行节点已删除 */
    export const label = "正在连接主机";
  `;
  assert.deepEqual(checkLegacyTerminology(cleanTs, "clean.ts", { isRust: false }), []);

  const rustWithLifetimeAndTest = `
    // 旧中心注释
    pub fn ok<'a>(state: State<'_, Remote>) -> &'a str {
      "主机在线"
    }
    #[cfg(test)]
    mod tests {
      #[test]
      fn no_legacy() {
        assert!(!"主机在线".contains("中心"));
      }
    }
  `;
  assert.deepEqual(checkLegacyTerminology(rustWithLifetimeAndTest, "ok.rs", { isRust: true }), []);

  const badRust = `
    pub fn bad(state: State<'_, Remote>) -> &'static str {
      "正在连接中心"
    }
  `;
  assert.equal(checkLegacyTerminology(badRust, "bad.rs", { isRust: true }).length, 1);
});

test("checkLegacyCompat catches v1 migrations, 3-endpoint fallback counting, and single-remote compat", () => {
  const root = makeTempRepo({
    "apps/desktop/src-tauri/src/remote/types.rs": `
      pub struct SavedV1 { pub remote: bool }
      pub struct Connection {
        pub mode: &'static str,
        pub active_host_id: String,
      }
    `,
    "apps/desktop/src-tauri/src/remote/pool.rs": `
      pub async fn poll() { let _ = "/v1/questions"; }
    `,
    "apps/gui/src/remote/storage.ts": `
      const PAIRING_KEY_V1 = "crossagents.mobile.pairing.v1";
      export const x = PAIRING_KEY_V1;
    `,
    "apps/gui/src/remote/hubSlot.ts": `
      export function poll() { return "/v1/runs"; }
    `,
    "apps/gui/src/bridge.d.ts": `
      export type ConnectionState = { mode: "local" | "remote"; activeHostId: string; hosts: []; clientName: string };
      export interface CrossAgentsBridge {
        connection?: {
          get(): Promise<ConnectionState>;
          use(mode: "local" | "remote"): Promise<ConnectionState>;
        };
      }
    `,
    "apps/gui/src/tauriBridge.ts": `
      export const f = () => invoke("connection_use", {});
    `,
    "crates/hub/src/legacy.rs": `
      pub fn lookup(k: AgentKey) -> DeviceKind { get_agent_by_name(k) }
    `,
  });

  try {
    const res = checkLegacyCompat(root);
    assert.equal(res.ok, false);
    for (const needle of [
      "SavedV1",
      "PAIRING_KEY_V1",
      "connection_use",
      "AgentKey",
      "get_agent_by_name",
      "DeviceKind",
      "/v1/questions",
      "/v1/runs",
      "single-remote field 'mode'",
      "single-remote method 'use()'",
    ]) {
      assert.ok(
        res.failures.some((f) => f.includes(needle)),
        `expected checkLegacyCompat to catch '${needle}', got:\n${res.failures.join("\n")}`,
      );
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkApiRouteParity passes on real repo and catches unregistered api.ts routes", () => {
  const real = checkApiRouteParity();
  assert.equal(real.ok, true, `unexpected route parity failures:\n${real.failures.join("\n")}`);
  assert.ok(real.hubRouteCount >= 70, `expected >= 70 hub routes, got ${real.hubRouteCount}`);
  assert.ok(real.checkedCalls >= 60, `expected >= 60 api.ts calls, got ${real.checkedCalls}`);

  const root = makeTempRepo({
    "crates/hub/src/api/mod.rs": `
      pub fn router() {
        Router::new()
          .route("/v1/info", get(info))
          .route("/v1/agents/{key}/name", post(rename))
      }
    `,
    "apps/gui/src/api.ts": `
      export const api = {
        info: () => request<any>("GET", "/v1/info"),
        rename: (id: string) => request<any>("POST", \`/v1/agents/\${enc(id)}/name\`),
        ghost: (id: string) => request<any>("POST", \`/v1/agents/\${enc(id)}/profile\`),
      };
    `,
  });
  try {
    const res = checkApiRouteParity(root);
    assert.equal(res.ok, false);
    assert.ok(res.failures.some((f) => f.includes("POST /v1/agents/{}/profile")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkRustPhysicalTotalLoc catches >1000 line Rust files even when padded with #[cfg(test)]", () => {
  const bigTestFile = [
    "pub fn ok() -> usize { 1 }",
    "#[cfg(test)]",
    "mod tests {",
    ...Array.from({ length: 1005 }, (_, i) => `  #[test] fn t_${i}() { assert_eq!(1, 1); }`),
    "}",
  ].join("\n");
  const root = makeTempRepo({
    "crates/demo/src/big.rs": bigTestFile,
  });
  try {
    const res = checkRustPhysicalTotalLoc(root, {
      axis2: { rustTotalMaxLoc: 1000, rustTotalOversizedFiles: {} },
    });
    assert.equal(res.ok, false);
    assert.ok(
      res.failures.some((f) => f.includes("crates/demo/src/big.rs") && f.includes("Rust total LOC > 1000")),
      `expected physical total LOC failure, got:\n${res.failures.join("\n")}`,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkApiVersionParity passes on real repo and catches Rust/GUI drift", () => {
  const real = checkApiVersionParity();
  assert.equal(real.ok, true, `unexpected API_VERSION drift:\n${real.failures.join("\n")}`);

  const root = makeTempRepo({
    "crates/api-types/src/devices.rs": 'pub const API_VERSION: &str = "v4";\n',
    "apps/gui/src/hubEvents.ts": 'export const API_VERSION = "v3";\n',
  });
  try {
    const res = checkApiVersionParity(root);
    assert.equal(res.ok, false);
    assert.ok(res.failures.some((f) => f.includes("(v4) !== ") && f.includes("(v3)")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("rustProdCode strips mid-file #[cfg(test)] items brace-aware and keeps subsequent production code", () => {
  const src = [
    "pub struct Engine {",
    "  #[cfg(test)]",
    "  test_hook: std::sync::Mutex<Option<String>>,",
    "  pub count: usize,",
    "}",
    "#[cfg(test)]",
    "mod tests;",
    "#[cfg(test)]",
    "fn test_only() {",
    "  let _ = Some(1).unwrap();",
    "}",
    "pub fn prod_after_test() -> usize {",
    "  let x = Some(42).unwrap();",
    "  x",
    "}",
  ].join("\n");

  const prod = rustProdCode(src);
  assert.equal(prod.includes("test_hook"), false);
  assert.equal(prod.includes("test_only"), false);
  assert.equal(prod.includes("Some(1).unwrap()"), false);
  assert.equal(prod.includes("pub count: usize,"), true);
  assert.equal(prod.includes("pub fn prod_after_test()"), true);
  assert.equal(prod.includes("Some(42).unwrap()"), true);
  assert.ok(prod.split("\n").length < src.split("\n").length, "stripped #[cfg(test)] lines should not inflate prod LOC");
  assert.equal(checkLegacyTerminology(`${src}\npub fn bad() -> &'static str { "正在连接中心" }`, "mid.rs", { isRust: true }).length, 1);
});

test("checkDuplicateRustImports passes on real repo and catches duplicate imports", () => {
  const real = checkDuplicateRustImports();
  assert.equal(real.ok, true, `unexpected duplicate Rust imports:\n${real.failures.join("\n")}`);

  const root = makeTempRepo({
    "crates/demo/src/lib.rs": `
      use std::collections::{HashMap, HashSet, HashMap};
      use crate::foo::{a::{X, Y, X}, b::Z};
      use crate::ok::{One, Two};
      const STR: &str = "use fake::{A, A};";
    `,
  });
  try {
    const res = checkDuplicateRustImports(root);
    assert.equal(res.ok, false);
    assert.ok(res.failures.some((f) => f.includes("std::collections::HashMap")));
    assert.ok(res.failures.some((f) => f.includes("crate::foo::a::X")));
    assert.equal(res.failures.length, 2, `expected 2 duplicate import failures, got:\n${res.failures.join("\n")}`);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkRustProdUnwraps supports optional extra crates/* and apps/* paths", () => {
  const root = makeTempRepo({
    "crates/link/src/lib.rs": "pub fn f() { let _ = Some(1).unwrap(); }\n",
    "apps/desktop/src-tauri/src/lib.rs": "pub fn g() { let _ = Some(2).unwrap(); }\n",
  });
  try {
    const res = checkRustProdUnwraps(root, {
      axis4: {
        rustProdUnwraps: {
          "crates/link/src": 0,
          "apps/desktop/src-tauri/src": 0,
        },
      },
    });
    assert.equal(res.unwrapSummary["crates/link/src"], 1);
    assert.equal(res.unwrapSummary["apps/desktop/src-tauri/src"], 1);
    assert.equal(res.failures.length, 2);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkAxis8 passes on real repo and catches stale mobile-pwa cache key or missing ts-rs clean", () => {
  const real = checkAxis8();
  assert.equal(real.failures.length, 0, `unexpected axis8 failures:\n${real.failures.join("\n")}`);

  const root = makeTempRepo({
    ".github/workflows/ci.yml": "cargo test -p crossagents-api-types --lib --locked\ngit diff --exit-code packages/protocol/bindings/\n",
    ".github/workflows/mobile-pwa.yml": "key: ${{ runner.os }}-wasm-pkg-${{ hashFiles('crates/link-wasm/**', 'crates/link/Cargo.toml', 'crates/link/src/proto.rs') }}\n",
    "apps/gui/package.json": JSON.stringify({ scripts: { test: "node --test src/remote/*.test.ts", "test:e2e": "x", "test:e2e:real-hub": "y" } }),
  });
  try {
    const res = checkAxis8(root);
    assert.ok(res.failures.some((f) => f.includes("Clean ts-rs bindings regeneration")));
    assert.ok(res.failures.some((f) => f.includes("crates/link/src/**")));
    assert.ok(res.failures.some((f) => f.includes("Cargo.lock")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("checkAxis8 rejects disabling multihost fixture typechecking", () => {
  const read = file => readFileSync(join(DEFAULT_ROOT, file), "utf8");
  const configPath = "apps/gui/tsconfig.json";
  const pkgPath = "apps/gui/package.json";
  const config = JSON.parse(read(configPath));
  const pkg = JSON.parse(read(pkgPath));
  const variants = [
    [configPath, { ...config, include: config.include.filter(path => path !== "scripts/e2e-multihost/*.ts") }],
    [configPath, { ...config, exclude: ["scripts/e2e-multihost"] }],
    [configPath, { ...config, compilerOptions: { ...config.compilerOptions, strict: false } }],
    [configPath, { ...config, compilerOptions: { ...config.compilerOptions, noCheck: true } }],
    [configPath, { ...config, compilerOptions: { ...config.compilerOptions, noImplicitAny: false } }],
    [configPath, { ...config, compilerOptions: { ...config.compilerOptions, strictNullChecks: false } }],
    [pkgPath, { ...pkg, scripts: { ...pkg.scripts, typecheck: "tsc --noEmit --noCheck" } }],
  ];
  for (const [path, value] of variants) {
    const root = makeTempRepo({
      [configPath]: read(configPath),
      [pkgPath]: read(pkgPath),
    });
    try {
      writeFileSync(join(root, path), JSON.stringify(value));
      const result = checkAxis8(root);
      assert.ok(result.failures.some(failure => failure.includes("Multihost fixture typecheck")), result.failures.join("\n"));
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("runArchGuard passes all 8 axes with cargo metadata on the real repository", () => {
  const res = runArchGuard({ requireCargo: true, quiet: true });
  assert.equal(res.results.length, 8, "expected 8 axes");
  assert.equal(res.ok, true, `arch-guard failed:\n${res.failures.join("\n")}`);
});
