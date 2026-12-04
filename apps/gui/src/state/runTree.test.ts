import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import type { RunDetail } from "@bindings/RunDetail";
import type { CrossAgentsBridge } from "../bridge";
import { notifyHostScopeChange, resetHostScopeForTests } from "../lib/hostScope.ts";
import { hubEventBus } from "../hubEvents.ts";
import { hubStore, peekHubResource } from "./hubCacheStore.ts";
import { foldRunTreeEvent, startRunTreeEvents, stopProjectRun } from "./runTree.ts";

const g = globalThis as Record<string, unknown>;
g.__BUILD__ ??= { dev: false, target: "desktop" };
g.__MOCK__ ??= false;

function makeDetail(id: string, status: RunDetail["run"]["status"] = "running"): RunDetail {
  return {
    run: {
      id,
      work_id: "w-1",
      goal: id,
      status,
      planner: "a-1",
      origin_chat_id: null,
      created_at: "2026-12-01T00:00:00Z",
      updated_at: "2026-12-01T00:00:00Z",
      landed: null,
      note: null,
      lead_note: null,
      continuation: null,
      config: { team: [], worker: "", repo: "/tmp", policy: { plan_approval: "auto", land: "manual" } },
    },
    tasks: [],
  } as unknown as RunDetail;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => { resolve = r; });
  return { promise, resolve };
}

beforeEach(() => {
  resetHostScopeForTests(false);
  notifyHostScopeChange("host-a", ["host-a", "host-b"]);
  hubStore.cache.resetAll();
});

test("flushPendingRuns drops stale in-flight api.getRun responses after host switch", async () => {
  const inflight = deferred<RunDetail>();
  const bridge = {
    request: async (method: string, path: string) => {
      if (method === "GET" && path === "/v1/runs/run-a") {
        const d = await inflight.promise;
        return { status: 200, body: JSON.stringify(d) };
      }
      return { status: 200, body: "{}" };
    },
    startEvents() {},
    onEvent: () => () => {},
    onStatus: () => () => {},
  } as unknown as CrossAgentsBridge;

  Object.defineProperty(globalThis, "window", { configurable: true, value: { crossagents: bridge } });
  try {
    startRunTreeEvents();
    hubStore.cache.seed("runTree", [makeDetail("run-a")], async () => [], { pinned: true });

    // Trigger scheduleRunRefresh("run-a") -> flushPendingRuns starts api.getRun("run-a")
    hubEventBus.dispatch(JSON.stringify({
      seq: 1,
      id: "ev-1",
      ts: "2026-12-01T00:00:01Z",
      schema: 1,
      type: "run.status_changed",
      data: { id: "run-a", to: "completed", note: null },
    }));
    await new Promise((r) => setTimeout(r, 270));

    // Host switches to host-b and seeds host-b's runTree while run-a GET is still in flight
    notifyHostScopeChange("host-b", ["host-a", "host-b"]);
    hubStore.cache.resetAll();
    hubStore.cache.seed("runTree", [makeDetail("run-b")], async () => [], { pinned: true });

    // Stale host-a response resolves now
    inflight.resolve(makeDetail("run-a", "completed"));
    await new Promise((r) => setTimeout(r, 20));

    const runsB = peekHubResource<RunDetail[]>("runTree") ?? [];
    assert.deepEqual(runsB.map((d) => d.run.id), ["run-b"]);
  } finally {
    Reflect.deleteProperty(globalThis, "window");
  }
});

test("stopProjectRun does not merge stale api.cancelRun response after host switch", async () => {
  const inflight = deferred<RunDetail>();
  const bridge = {
    request: async (method: string, path: string) => {
      if (method === "POST" && path === "/v1/runs/run-a/cancel") {
        const d = await inflight.promise;
        return { status: 200, body: JSON.stringify(d) };
      }
      return { status: 200, body: "{}" };
    },
    startEvents() {},
    onEvent: () => () => {},
    onStatus: () => () => {},
  } as unknown as CrossAgentsBridge;

  Object.defineProperty(globalThis, "window", { configurable: true, value: { crossagents: bridge } });
  try {
    hubStore.cache.seed("runTree", [makeDetail("run-a")], async () => [], { pinned: true });
    const pendingStop = stopProjectRun("run-a");

    // Host switches to host-b before cancelRun resolves
    notifyHostScopeChange("host-b", ["host-a", "host-b"]);
    hubStore.cache.resetAll();
    hubStore.cache.seed("runTree", [makeDetail("run-b")], async () => [], { pinned: true });

    inflight.resolve(makeDetail("run-a", "cancelled"));
    await pendingStop;

    const runsB = peekHubResource<RunDetail[]>("runTree") ?? [];
    assert.deepEqual(runsB.map((d) => d.run.id), ["run-b"]);
  } finally {
    Reflect.deleteProperty(globalThis, "window");
  }
});

test("work membership changes refresh the server round number", async () => {
  startRunTreeEvents();
  const initial = makeDetail("run-a");
  initial.run.work_id = null;
  const grouped = { ...initial, run: { ...initial.run, work_id: "w-1" }, round: 3 };
  hubStore.cache.getOrCreate<RunDetail[]>("runTree", async () => [grouped], { pinned: true }).seed([initial]);
  const status = hubEventBus.getStatus();
  hubEventBus.setStatus("connected");
  hubEventBus.dispatch(JSON.stringify({
    seq: 10,
    id: "ev-work",
    ts: "2026-12-01T00:00:02Z",
    schema: 1,
    type: "work.updated",
    data: { work: { id: "w-1" } },
  }));
  await new Promise((resolve) => setTimeout(resolve, 20));
  const [run] = peekHubResource<RunDetail[]>("runTree") ?? [];
  hubEventBus.setStatus(status);
  assert.equal(run?.run.work_id, "w-1");
  assert.equal(run?.round, 3);
});


test("turn completion revalidates round activity even when lifecycle stays running", async () => {
  const initial = { ...makeDetail("run-a"), activity: "working" as const };
  const settled = { ...initial, activity: "retrying" as const };
  const bridge = {
    request: async (method: string, path: string) => {
      assert.equal(method, "GET");
      assert.equal(path, "/v1/runs/run-a");
      return { status: 200, body: JSON.stringify(settled) };
    },
    startEvents() {},
    onEvent: () => () => {},
    onStatus: () => () => {},
  } as unknown as CrossAgentsBridge;
  Object.defineProperty(globalThis, "window", { configurable: true, value: { crossagents: bridge } });
  try {
    startRunTreeEvents();
    hubStore.cache.seed("runTree", [initial], async () => [], { pinned: true });
    hubEventBus.dispatch(JSON.stringify({
      seq: 20, id: "ev-turn-error", ts: "2026-12-01T00:00:03Z", schema: 1,
      type: "agent.turn_completed", data: { id: "a-1", message_id: "m-1", stop_reason: "error" },
    }));
    await new Promise((resolve) => setTimeout(resolve, 300));
    assert.equal(peekHubResource<RunDetail[]>("runTree")?.[0].activity, "retrying");
    assert.equal(peekHubResource<RunDetail[]>("runTree")?.[0].run.status, "running");
  } finally {
    Reflect.deleteProperty(globalThis, "window");
  }
});

test("task events invalidate only that task's old verification projection until RunDetail refreshes", () => {
  const run: RunDetail = {
    ...makeDetail("run-a"),
    task_verification: { "task-a": "current", "task-b": "current" },
  };
  const event = {
    seq: 1, id: "ev-1", ts: "2026-12-01T00:00:01Z", schema: 1,
    type: "task.status_changed" as const,
    data: { run_id: "run-a", id: "task-a", key: "a", from: "passed" as const, to: "verifying" as const, assignee: null },
  };
  const [changed] = foldRunTreeEvent([run], event);
  assert.deepEqual(changed.task_verification, { "task-b": "current" });
  assert.deepEqual(run.task_verification, { "task-a": "current", "task-b": "current" });
  const [checked] = foldRunTreeEvent([changed], {
    ...event, type: "task.checked",
    data: { run_id: "run-a", id: "task-b", key: "b", expected_commands: [], checks: [] },
  });
  assert.deepEqual(checked.task_verification, {});
});
