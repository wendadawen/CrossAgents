import assert from "node:assert/strict";
import { test } from "node:test";
import type { AccountQuota, PluginInfo } from "../../protocol/src/index.ts";
import { createBrowserHost, createMemoryHost, defaultCapabilitiesFor } from "./host.ts";
import {
  applyModelPolicy,
  catalogModels,
  emptyReasonMessage,
  isAccountUsable,
  projectSelectableModels,
} from "./modelPicker.ts";

function makeQuota(id: string, provider: string, loggedIn: boolean, modelId: string): AccountQuota {
  return {
    account: { id, provider, label: id, home: `/tmp/${id}`, created_at: "2026-01-01T00:00:00Z" },
    status: {
      logged_in: loggedIn,
      auth_mode: null,
      email: null,
      plan: null,
      subscription_until: null,
      rate_limits: [],
      limit_reached: false,
      credits: null,
      limits: [],
      reset_credits: [],
      source: null,
      as_of: null,
      note: null,
      login_unknown: false,
    },
    models: [{ id: modelId, name: modelId, description: null, context_window: null, speeds: [] }],
    agents: [],
  };
}

test("createBrowserHost applies kind defaults, memory-storage fallback, and overrides", async () => {
  const copied: string[] = [];
  const opened: string[] = [];
  const notified: string[] = [];
  const desktop = createBrowserHost({
    kind: "desktop",
    writeClipboard: async (text) => {
      copied.push(text);
    },
    openExternal: async (url) => {
      opened.push(url);
    },
    openPath: async () => ({ copy: true }),
    notify: (notice) => {
      notified.push(notice.title);
    },
  });

  assert.equal(desktop.kind, "desktop");
  assert.equal(desktop.transport, "local-hub");
  desktop.storage.set("k", "v");
  assert.equal(desktop.storage.get("k"), "v");
  desktop.storage.remove("k");
  assert.equal(desktop.storage.get("k"), null);

  await desktop.clipboard.writeText("hello");
  await desktop.external.openUrl("https://example.com");
  assert.deepEqual(await desktop.external.openPath?.("/v1/agents/a1", "a.md"), { copy: true });
  await desktop.notify.send({ title: "Hi", body: "World" });

  assert.deepEqual(copied, ["hello"]);
  assert.deepEqual(opened, ["https://example.com"]);
  assert.deepEqual(notified, ["Hi"]);

  const mobile = createBrowserHost({ kind: "mobile" });
  assert.equal(mobile.transport, "iroh-quic");
  assert.equal(mobile.external.openPath, undefined);
});

test("createMemoryHost provides deterministic headless ports without DOM", async () => {
  const host = createMemoryHost({
    kind: "web",
    initialStorage: { theme: "dark" },
  });

  assert.equal(host.kind, "web");
  assert.equal(host.transport, "iroh-wasm");
  assert.equal(host.storage.get("theme"), "dark");

  host.storage.set("draft", "hello");
  assert.equal(host.storage.get("draft"), "hello");
  host.storage.remove("draft");
  assert.equal(host.storage.get("draft"), null);

  await host.clipboard.writeText("copied-token");
  await host.external.openUrl("https://crossagents.example");
  await host.external.openPath?.("/v1/agents/a1", "README.md");
  await host.notify.send({ title: "Done", body: "Finished run", agentId: "a1" });

  assert.deepEqual(host.writtenClipboard, ["copied-token"]);
  assert.deepEqual(host.openedUrls, ["https://crossagents.example"]);
  assert.deepEqual(host.openedPaths, [{ scope: "/v1/agents/a1", path: "README.md" }]);
  assert.deepEqual(host.notifications, [{ title: "Done", body: "Finished run", agentId: "a1" }]);
});

test("capability flags distinguish desktop, mobile, and web host shells", () => {
  const desktop = defaultCapabilitiesFor("desktop");
  const mobile = defaultCapabilitiesFor("mobile");
  const web = defaultCapabilitiesFor("web");

  assert.equal(desktop.localHub, true);
  assert.equal(desktop.openPath, true);
  assert.equal(desktop.nativeBrowser, true);
  assert.equal(desktop.windowCommands, true);
  assert.equal(desktop.webPush, false);

  assert.equal(mobile.localHub, false);
  assert.equal(mobile.tunnel, true);
  assert.equal(mobile.pairing, true);
  assert.equal(mobile.updates, true);
  assert.equal(mobile.openPath, false);
  assert.equal(mobile.windowCommands, false);

  assert.equal(web.localHub, false);
  assert.equal(web.tunnel, true);
  assert.equal(web.webPush, true);
  assert.equal(web.updates, false);
  assert.equal(web.windowCommands, false);
});

test("core modelPicker projects runnable plugins, usable accounts, and empty reasons purely", () => {
  const claude: PluginInfo = {
    name: "claude",
    models: ["claude-sonnet-4-5"],
    all_models: ["claude-opus-4-5", "claude-sonnet-4-5"],
    selection: { mode: "selected", models: ["claude-sonnet-4-5"] },
    models_pinned: false,
    driver: "claude-native",
    capabilities: {
      streaming: true,
      interrupt: true,
      steer: true,
      mcp: true,
      multi_session: false,
      resume: true,
      move_cwd: false,
      fork: true,
      rollback: false,
      revert_files: false,
      set_model: true,
      structured_diff: false,
      usage: false,
      rate_limits: false,
      permission_callback: true,
      compaction: false,
      attachments: null,
    },
    multi_account: true,
    efforts: [],
    efforts_by_model: {},
    speeds_by_model: {},
    cli: {
      installed: true,
      probing: false,
      below_minimum: false,
      unverified: false,
      can_upgrade: false,
      self_checking: false,
    },
  };

  const accounts: AccountQuota[] = [
    makeQuota("off", "claude", false, "claude-opus-4-5"),
    makeQuota("ok", "claude", true, "claude-sonnet-4-5"),
  ];

  assert.equal(isAccountUsable(accounts[0]), false);
  assert.equal(isAccountUsable(accounts[1]), true);
  assert.deepEqual(catalogModels(claude, accounts, "ok"), ["claude-sonnet-4-5"]);
  assert.deepEqual(applyModelPolicy(["a", "b"], { mode: "selected", models: ["b"] }), ["b"]);

  const proj = projectSelectableModels([claude], accounts, { quotaLoaded: true });
  assert.deepEqual(proj.usablePlugins.map((p) => p.name), ["claude"]);
  assert.deepEqual(proj.defaultChoice(), { plugin: "claude", model: "claude-sonnet-4-5" });
  assert.equal(proj.emptyReason, null);

  const noLogin = projectSelectableModels([claude], [accounts[0]], { quotaLoaded: true });
  assert.equal(noLogin.emptyReason, "no_login");
  assert.equal(emptyReasonMessage(noLogin.emptyReason), "请先登录账号");
});
