import assert from "node:assert/strict";
import { test } from "node:test";
import {
  cliSectionTitle,
  egressScanTitle,
  formatAccountLabel,
  formatEgressLabel,
  hubSubject,
  projectDirPlaceholder,
} from "./perspective.ts";

const LOCAL = { remote: false, hubName: "dev-mac" };
const REMOTE = { remote: true, hubName: "dev-mac" };
const REMOTE_UNNAMED = { remote: true };

test("hubSubject adapts between local and remote", () => {
  assert.equal(hubSubject(LOCAL), "本机");
  assert.equal(hubSubject(REMOTE), "dev-mac");
  assert.equal(hubSubject(REMOTE_UNNAMED), "主机");
});

test("section titles and hints never call remote hub '本机'", () => {
  assert.equal(cliSectionTitle(LOCAL), "本机的 CLI");
  assert.equal(cliSectionTitle(REMOTE), "dev-mac 的 CLI");
  assert.doesNotMatch(egressScanTitle(REMOTE), /本机/);
  assert.doesNotMatch(projectDirPlaceholder(REMOTE), /本机/);
});

test("formatAccountLabel rewrites legacy local labels for remote view and preserves custom names", () => {
  assert.equal(formatAccountLabel("本机 Claude 登录", "claude", REMOTE), "Claude（dev-mac）");
  assert.equal(formatAccountLabel("本机的 Antigravity", "agy", REMOTE), "Antigravity（dev-mac）");
  assert.equal(formatAccountLabel("本机 Claude 登录", "claude", LOCAL), "Claude（本机）");
  assert.equal(formatAccountLabel("工作主号", "claude-work", REMOTE), "工作主号");
  assert.equal(formatAccountLabel(null, "codex", REMOTE), "codex");
  assert.equal(formatAccountLabel("本机登录", "cursor", LOCAL), "本机登录");
  assert.equal(formatAccountLabel("本机登录", "cursor", REMOTE), "dev-mac 的登录");
});

test("formatEgressLabel makes Hub egress unambiguous on phone", () => {
  assert.equal(formatEgressLabel("直连 (Direct)", "direct", REMOTE), "dev-mac 无代理");
  assert.equal(formatEgressLabel("直连 (Direct)", "direct", LOCAL), "无代理");
  assert.equal(formatEgressLabel("本机 :7890", "local", REMOTE), "dev-mac :7890");
  assert.equal(formatEgressLabel("本机 :7890", "local", LOCAL), "本机 :7890");
  assert.equal(formatEgressLabel("系统代理 (http://127.0.0.1:7890)", "system", REMOTE), "dev-mac 系统代理 (http://127.0.0.1:7890)");
  assert.equal(formatEgressLabel("HK 节点 (http://127.0.0.1:7891)", "custom", REMOTE), "HK 节点 (http://127.0.0.1:7891)");
});
