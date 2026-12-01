import assert from "node:assert/strict";
import { test } from "node:test";
import { hasKey, t } from "./i18n.ts";
import { newChatRequest, resolveChatChoice, sessionStateKey } from "./sessionChoice.ts";

test("a new chat is made as the same agent request as before", () => {
  assert.deepEqual(newChatRequest({ plugin: "claude", model: "claude-opus-4-1" }, "修一下登录页\n细节如下", "", undefined), {
    topic: "修一下登录页",
    plugin: "claude",
    driver: null,
    model: "claude-opus-4-1",
    role: "worker",
    cwd: "",
    config: {},
    profile: { avatar: null, color: null },
  });
  assert.deepEqual(newChatRequest({ plugin: "claude", model: "claude-opus-4-1", account: "claude-max" }, "hi", "C:/work/shop", "high").config, {
    account: "claude-max",
    effort: "high",
  });
  // The speed tier goes in the config beside the effort; Standard says nothing.
  assert.deepEqual(newChatRequest({ plugin: "codex", model: "gpt-6.2-sol" }, "hi", "", "high", "priority").config, { effort: "high", speed: "priority" });
  assert.deepEqual(newChatRequest({ plugin: "codex", model: "gpt-6.2-sol" }, "hi", "", undefined, undefined).config, {});
});

test("states have a readable name", () => {
  assert.equal(t(sessionStateKey("idle")), "空闲");
  assert.equal(t(sessionStateKey("busy")), "占用中");
  assert.equal(t(sessionStateKey("archived")), "已归档");
  assert.equal(t(sessionStateKey("something-new")), "状态未知");
});

test("every key this module can return is in the dictionary", () => {
  const keys = ["session.state.idle", "session.state.busy", "session.state.archived", "session.state.other"];
  assert.deepEqual(keys.filter((k) => !hasKey(k)), []);
});

test("resolveChatChoice falls back to defaultChoice when remembered choice is unusable", () => {
  const fallback = { plugin: "claude", model: "claude-sonnet" };
  const picker = {
    isValidChoice: (c?: { plugin: string; model: string; account?: string }) =>
      c?.plugin === "claude" && c.model === "claude-sonnet" && c.account !== "off",
    defaultChoice: () => fallback,
  };
  assert.deepEqual(resolveChatChoice({ plugin: "codex", model: "gpt-5" }, picker), fallback);
  assert.deepEqual(resolveChatChoice({ plugin: "claude", model: "claude-sonnet", account: "off" }, picker), fallback);
  assert.deepEqual(resolveChatChoice({ plugin: "claude", model: "claude-sonnet", account: "ok" }, picker), {
    plugin: "claude",
    model: "claude-sonnet",
    account: "ok",
  });
});
