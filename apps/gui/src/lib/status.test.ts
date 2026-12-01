import assert from "node:assert/strict";
import { test } from "node:test";
import type { AgentStatus } from "@bindings/AgentStatus";
import type { TaskStatus } from "@bindings/TaskStatus";
import { agentTone, statusLabel, taskTone } from "./status.ts";

test("agentTone maps known agent statuses and falls back cleanly", () => {
  assert.deepEqual(agentTone("running"), { color: "accent", live: true });
  assert.deepEqual(agentTone("starting"), { color: "warn", live: true });
  assert.deepEqual(agentTone("idle"), { color: "ok" });
  assert.deepEqual(agentTone("stopped"), { color: "off" });
  assert.deepEqual(agentTone("error"), { color: "danger" });
  assert.deepEqual(agentTone("unknown" as AgentStatus), { color: "" });
});

test("taskTone maps terminal, active and waiting task statuses", () => {
  assert.deepEqual(taskTone("pending"), { color: "off" });
  assert.deepEqual(taskTone("running"), { color: "accent", live: true });
  assert.deepEqual(taskTone("waiting_answer"), { color: "warn" });
  assert.deepEqual(taskTone("passed"), { color: "ok" });
  assert.deepEqual(taskTone("merged"), { color: "ok" });
  assert.deepEqual(taskTone("failed"), { color: "danger" });
  assert.deepEqual(taskTone("other" as TaskStatus), { color: "" });
});

test("statusLabel translates known statuses and formats unknown snake_case", () => {
  assert.equal(statusLabel("running"), "进行中");
  assert.equal(statusLabel("awaiting_approval"), "待审批");
  assert.equal(statusLabel("waiting_answer"), "等回答");
  assert.equal(statusLabel("custom_state_name"), "custom state name");
});
