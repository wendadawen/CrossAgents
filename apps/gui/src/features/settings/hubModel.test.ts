import assert from "node:assert/strict";
import { test } from "node:test";
import type { HubStatus } from "../../bridge.d.ts";
import { busyAgents, formatUptime, isRemoteRefusal, isUnknownRoute, staleHubText, toHubView } from "./hubModel.ts";

const status = (extra: Partial<HubStatus> = {}): HubStatus => ({
  running: true, pid: 1, running_version: "0.3.70", shipped_version: "0.3.70", ui_version: "0.3.71",
  update_available: false, older_than_ui: false, started_at: "2026-11-30T09:00:00Z", uptime_secs: 3720,
  manually_stopped: false, ...extra,
});

test("uptime reads in the two largest units", () => {
  assert.equal(formatUptime(20), "不到 1 分钟");
  assert.equal(formatUptime(12 * 60), "12 分钟");
  assert.equal(formatUptime(3720), "1 小时 2 分");
  assert.equal(formatUptime(3 * 3600), "3 小时");
  assert.equal(formatUptime(2 * 86400 + 4 * 3600 + 5 * 60), "2 天 4 小时");
  assert.equal(formatUptime(null), "—");
});

test("busy agents are the running and starting ones", () => {
  assert.equal(busyAgents([{ status: "running" }, { status: "starting" }, { status: "idle" }, { status: "stopped" }]), 2);
  assert.equal(busyAgents(undefined), 0);
});

test("a running hub shows version, uptime, workers and a newer shipped version", () => {
  const v = toHubView(status({ update_available: true, shipped_version: "0.3.72" }), [{ status: "running" }]);
  assert.deepEqual([v.state, v.stateWord, v.version, v.uptime, v.busy, v.update], ["running", "在运行", "0.3.70", "1 小时 2 分", 1, "0.3.72"]);
  assert.deepEqual([v.canStart, v.canStop, v.canRestart], [false, true, true]);
});

test("a stopped hub offers only start; who stopped it decides the word", () => {
  const stopped = toHubView(status({ running: false, manually_stopped: true, running_version: null, uptime_secs: null }), []);
  assert.deepEqual([stopped.stateWord, stopped.version, stopped.uptime, stopped.busy, stopped.update], ["已停止", "—", "—", null, null]);
  assert.deepEqual([stopped.canStart, stopped.canStop, stopped.canRestart], [true, false, false]);
  assert.equal(toHubView(status({ running: false }), []).stateWord, "没在运行");
});

test("the stale banner needs a running hub older than the window", () => {
  assert.equal(staleHubText(status({ older_than_ui: true })), "后台 Hub 是旧版本 0.3.70，部分功能用不了");
  assert.equal(staleHubText(status()), null);
  assert.equal(staleHubText(status({ running: false, older_than_ui: true })), null);
  assert.equal(staleHubText(undefined), null);
});

test("only a bare 404 is an unknown route", () => {
  assert.equal(isUnknownRoute(404, ""), true);
  assert.equal(isUnknownRoute(404, " \n"), true);
  assert.equal(isUnknownRoute(404, '{"error":{"code":"not_found","message":"x"}}'), false);
  assert.equal(isUnknownRoute(500, ""), false);
});

test("a remote-mode refusal is told apart from a failure", () => {
  assert.equal(isRemoteRefusal("远程模式下没有本机 Hub 可管理"), true);
  assert.equal(isRemoteRefusal("spawn failed"), false);
});
