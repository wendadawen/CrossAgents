import assert from "node:assert/strict";
import { test } from "node:test";
import type { HumanItem } from "@bindings/HumanItem";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { DEFAULT_POLICY, presetPolicy } from "./policy.ts";
import { dismissTodo, dismissedTodoKeys, todoCount, todoItems, visibleTodos, type TodoItem, type TodoRun } from "./todos.ts";

const now = Date.parse("2026-11-01T12:00:00Z");
const at = (hour: number) => `2026-11-01T${String(hour).padStart(2, "0")}:00:00Z`;
const human = (id: string, extra: Partial<HumanItem> = {}): HumanItem => ({
  id, from: "leo", kind: "question", status: "open", text: `Question ${id}`,
  run_id: null, task_id: null, detail: null, options: [], default: null,
  timeout_at: null, answer: null, answered_at: null, action: null, created_at: at(4), ...extra,
});
// Only the fields the derivation consumes are needed for these legacy snapshots.
const run = (extra: Partial<Run> = {}): Run => ({
  id: "run", planner: "leo", title: "Work", status: "running", created_at: at(1), updated_at: at(10), note: null,
  config: { auto_approve: false, policy: DEFAULT_POLICY }, ...extra,
} as Run);
const task = (extra: Partial<Task> = {}): Task => ({
  id: "task", run_id: "run", title: "Deliver", status: "passed", assignee: "leo", issuer: "lead",
  created_at: at(2), updated_at: at(11), handoffs: [], ...extra,
} as Task);
const derive = (items: HumanItem[] = [], runs: TodoRun[] = []) => todoItems({ items, runs, now });

test("two items from one agent survive deduplication and count as two", () => {
  const first = human("one");
  const second = human("two", { kind: "notice" });
  const items = derive([first, second, first]);
  assert.deepEqual(items.map((item) => item.id), ["one", "two"]);
  assert.equal(todoCount(items), 2);
  assert.deepEqual(items.map((item) => item.action), ["answer", "view"]);
  assert.equal(items[0].href, "#/s/leo/questions/one");
  assert.equal(derive([{ ...first, status: "answered" }, second]).length, 1);
  assert.equal(derive([first, second]).length, 2); // opening a session supplies no dismissal
});

test("completed unread, idle, ordinary work and recent defaults are not human work", () => {
  const finished = { run: run({ status: "completed" }), tasks: [task({ status: "merged" })], unread: { leo: { kind: "done", at: now } } };
  assert.deepEqual(derive([], [finished, { run: run({ id: "active" }), tasks: [] }]), []);
  assert.deepEqual(derive([human("default", { status: "defaulted", answered_at: at(11) }), human("dismissed", { status: "dismissed" })]), []);
});

test("auto approval does not invent approval cards; actual human requests remain", () => {
  for (const preset of ["semi", "full"] as const) {
    const r = run({ status: "awaiting_approval" });
    r.config = { ...r.config, policy: presetPolicy(preset) };
    assert.deepEqual(derive([], [{ run: r, tasks: [] }]), []);
    assert.equal(derive([human("tool", { action: "approval", run_id: r.id })], [{ run: r, tasks: [] }]).length, 1);
  }
  const manual = run({ status: "awaiting_approval" });
  assert.equal(derive([], [{ run: manual, tasks: [] }])[0].href, "#/runs/run");
  const legacy = { ...manual, config: { ...manual.config, auto_approve: true } };
  assert.deepEqual(derive([], [{ run: legacy, tasks: [] }]), []);
  const request = human("approval", { action: "approval", run_id: manual.id });
  assert.deepEqual(derive([request], [{ run: manual, tasks: [] }]).map((item) => item.id), [request.id]);
});

test("oldest wait comes first; activity timestamps and input order do not change it", () => {
  // A run without a planner: the person decides its passed tasks, so they are todos.
  const r = { ...run({ status: "awaiting_approval", planner: "" }), pending_since: at(8) };
  const t = { ...task({ issuer: null }), pending_since: at(3) };
  const inputs = [human("late", { created_at: at(9) }), human("early", { created_at: at(2), timeout_at: at(1) })];
  const details = [{ run: r, tasks: [t] }];
  const result = derive(inputs, details);
  assert.deepEqual(result.map((item) => item.id), ["early", "task", "run", "late"]);
  r.updated_at = at(0);
  t.updated_at = at(0);
  assert.deepEqual(derive(inputs.slice().reverse(), details), result);
  assert.deepEqual(todoItems({ items: inputs, runs: details, now: now + 86400000 }), result);
  // Legacy records without a transition timestamp have a stable creation-time fallback.
  assert.equal(derive([], [{ run: run({ planner: "" }), tasks: [task({ issuer: null })] }])[0].since, at(2));
});

test("cap defaults to three, reports remaining items, and expands without mutating input", () => {
  const items = derive([1, 2, 3, 4, 5].map((id) => human(String(id))));
  assert.deepEqual(visibleTodos(items), { items: items.slice(0, 3), remaining: 2 });
  assert.deepEqual(visibleTodos(items, { expanded: true }), { items, remaining: 0 });
  assert.deepEqual(visibleTodos(items, { cap: 2, expanded: false }), { items: items.slice(0, 2), remaining: 3 });
  assert.equal(items.length, 5);
  assert.deepEqual(visibleTodos([]), { items: [], remaining: 0 });
});

test("latest handoff determines task waiting order ahead of creation time", () => {
  const handoff = (hour: number) => ({ at: at(hour) } as Task["handoffs"][number]);
  // Person-decided tasks: a run without a planner and tasks without an issuer.
  const personRun = run({ planner: "" });
  const olderTask = task({ id: "created-first", created_at: at(1), issuer: null, handoffs: [handoff(2), handoff(8)] });
  const newerTask = task({ id: "created-later", created_at: at(3), issuer: null, handoffs: [handoff(5)] });
  const details = [{ run: personRun, tasks: [olderTask, newerTask] }];
  const result = derive([], details);
  assert.deepEqual(result.map(({ id, since }) => ({ id, since })), [
    { id: "created-later", since: at(5) },
    { id: "created-first", since: at(8) },
  ]);
  olderTask.updated_at = at(0);
  newerTask.updated_at = at(11);
  assert.deepEqual(derive([], details), result);
  // Explicit transition times override the legacy handoff approximation.
  assert.equal(derive([], [{ run: personRun, tasks: [{ ...olderTask, pending_since: at(9) }] }])[0].since, at(9));
  assert.equal(derive([], [{ run: personRun, tasks: [task({ issuer: null, handoffs: [] })] }])[0].since, at(2));
});

test("unavailable runs and missing tasks retain the todo and explain the missing target", () => {
  const missingRun = derive([human("lost-run", { action: "approval", run_id: "deleted" })])[0];
  assert.equal(missingRun.href, undefined);
  assert.match(missingRun.reason!, /工作.*删除/);
  const missingTask = derive([human("lost-task", { action: "approval", run_id: "run", task_id: "deleted" })], [{ run: run(), tasks: [] }])[0];
  assert.equal(missingTask.href, undefined);
  assert.match(missingTask.reason!, /任务找不到/);
  assert.equal(missingTask.id, "lost-task");
});

test("task approval and acceptance use persistent task destinations with escaped IDs", () => {
  const r = run({ id: "run / 1", planner: "" });
  const t = task({ id: "task / 1", run_id: r.id, issuer: null });
  const approval = human("approval", { action: "approval", run_id: r.id, task_id: t.id });
  const items = derive([approval], [{ run: r, tasks: [t, t] }]);
  assert.equal(items.length, 2);
  assert.ok(items.every((item) => item.href === "#/runs/run%20%2F%201/tasks/task%20%2F%201"));
  assert.equal(items.find((item) => item.kind === "acceptance")?.action, "confirm");
});

test("passed tasks in a run with a planner are the lead's to accept, not the person's", () => {
  // The planner is the default issuer (tasks.rs issuer_or); acceptance is its decision.
  assert.deepEqual(derive([], [{ run: run(), tasks: [task({ issuer: "lead" })] }]), []);
  assert.deepEqual(derive([], [{ run: run(), tasks: [task({ issuer: null })] }]), []);
  assert.deepEqual(derive([], [{ run: run(), tasks: [task({ issuer: "lead", status: "passed" }), task({ id: "other", issuer: null })] }]), []);
  // The nav badge counts todoItems, so it must not count these either.
  assert.equal(todoCount(derive([], [{ run: run(), tasks: [task({ issuer: "lead" })] }])), 0);
});

test("a task the person decides is still a todo: a run with no planner and no issuer", () => {
  const items = derive([], [{ run: run({ planner: "" }), tasks: [task({ issuer: null })] }]);
  assert.equal(items.length, 1);
  assert.equal(items[0].kind, "acceptance");
  assert.equal(items[0].action, "confirm");
  assert.equal(items[0].href, "#/runs/run/tasks/task");
  // An issuer names the agent that decides, so the person has nothing to do even without a planner.
  assert.deepEqual(derive([], [{ run: run({ planner: "" }), tasks: [task({ issuer: "lead" })] }]), []);
});

test("failures managed by a running issuer are quiet; paused or failed work needs intervention", () => {
  assert.deepEqual(derive([], [{ run: run(), tasks: [task({ status: "failed" })] }]), []);
  for (const status of ["paused", "failed"] as const) {
    const items = derive([], [{ run: run({ status, note: "Needs recovery" }), tasks: [task({ status: "failed" })] }]);
    assert.equal(items.length, 1);
    assert.equal(items[0].kind, "failure");
    assert.equal(items[0].summary, "Needs recovery");
    assert.equal(items[0].href, "#/runs/run");
  }
});

test("todos stay until the hub records an answer, however often they are derived", () => {
  const items = ["1", "2", "3", "4"].map((id) => human(id, { created_at: at(Number(id)) }));
  const todos = derive(items);
  assert.equal(todos.length, 4);
  assert.equal(visibleTodos(todos).remaining, 1);
  assert.equal(visibleTodos(todos, { expanded: true }).items.length, 4);
  assert.deepEqual(derive(items), todos);
  assert.equal(derive(items.map((i) => (i.id === "1" ? { ...i, status: "answered" } : i))).length, 3);
});

const landing = { mode: "merge", by: "lead", reference: "abc123", at: at(9) } as NonNullable<Run["landed"]>;

test("a failed run that already landed is no longer a todo; an unlanded failure still is", () => {
  const landed = run({ id: "landed", status: "failed", landed: landing, note: "1 of 9 tasks did not merge" });
  assert.deepEqual(derive([], [{ run: landed, tasks: [] }]), []);
  const unlanded = run({ id: "unlanded", status: "failed", landed: null, note: "1 of 9 tasks did not merge" });
  assert.equal(derive([], [{ run: unlanded, tasks: [] }]).length, 1);
  // Only a failed run is exempt by landing; a paused one still needs the person.
  const paused = run({ id: "paused", status: "paused", landed: landing });
  assert.equal(derive([], [{ run: paused, tasks: [] }]).length, 1);
});

test("a failed run superseded by a later round of the same work is no longer a todo", () => {
  const first = run({ id: "round-1", work_id: "w1", status: "failed", created_at: at(1), note: "first" });
  const second = run({ id: "round-2", work_id: "w1", status: "running", created_at: at(5) });
  const other = run({ id: "other-work", work_id: "w2", status: "failed", created_at: at(2), note: "other" });
  const standalone = run({ id: "standalone", work_id: null, status: "failed", created_at: at(1), note: "standalone" });
  const result = derive([], [{ run: first, tasks: [] }, { run: second, tasks: [] }, { run: other, tasks: [] }, { run: standalone, tasks: [] }]);
  assert.deepEqual(result.map((item) => item.id).sort(), ["other-work", "standalone"]);
  // The newest round of a failed work is what the person must look at.
  const latest = run({ id: "round-3", work_id: "w1", status: "failed", created_at: at(7), note: "latest" });
  const after = derive([], [{ run: first, tasks: [] }, { run: second, tasks: [] }, { run: latest, tasks: [] }]);
  assert.deepEqual(after.map((item) => item.id), ["round-3"]);
  // With the newest round failed, only it remains; the older failed round is superseded.
  assert.equal(derive([], [{ run: first, tasks: [] }, { run: latest, tasks: [] }]).length, 1);
});

test("a dismissed failure stays hidden for that wait and shows again after a new wait", () => {
  const failed = { ...run({ id: "dismiss-me", status: "failed", note: "boom", created_at: at(1) }), pending_since: at(3) };
  const details = [{ run: failed, tasks: [] }];
  const [shown] = derive([], details);
  assert.equal(shown.since, at(3));
  assert.equal(todoItems({ items: [], runs: details, now, dismissed: new Set([`failure:dismiss-me\u0000${at(3)}`]) }).length, 0);
  // A later wait (new pending_since) is a new fact.
  const again = [{ run: { ...failed, pending_since: at(8) }, tasks: [] }];
  assert.equal(todoItems({ items: [], runs: again, now, dismissed: new Set([`failure:dismiss-me\u0000${at(3)}`]) }).length, 1);
});

test("知道了 removes a failure, persists it on this device, and leaves other kinds alone", () => {
  const writes = new Map<string, string>();
  const fake = {
    getItem: (key: string) => writes.get(key) ?? null,
    setItem: (key: string, value: string) => writes.set(key, value),
  };
  Object.defineProperty(globalThis, "localStorage", { value: fake, configurable: true });
  try {
    const failed = run({ id: "ack-run", status: "failed", note: "x", created_at: at(1) });
    const details = [{ run: failed, tasks: [] }];
    const [item] = derive([], details);
    dismissTodo(item);
    assert.equal(derive([], details).length, 0);
    assert.ok(dismissedTodoKeys().size >= 1);
    assert.ok([...writes.values()].some((value) => value.includes("ack-run")));
    // Non-failure kinds are never dismissed by this path.
    const question: TodoItem = { id: "q", agent: "leo", kind: "question", summary: "q", action: "answer", href: undefined, since: at(1) };
    dismissTodo(question);
    assert.equal(derive([human("q")]).length, 1);
  } finally {
    Reflect.deleteProperty(globalThis, "localStorage");
  }
});

test("when storage is unavailable, the dismissal still holds for this session", () => {
  const broken = { getItem: () => { throw new Error("blocked"); }, setItem: () => { throw new Error("blocked"); } };
  Object.defineProperty(globalThis, "localStorage", { value: broken, configurable: true });
  try {
    const failed = run({ id: "blocked-run", status: "failed", note: "x", created_at: at(1) });
    const details = [{ run: failed, tasks: [] }];
    dismissTodo(derive([], details)[0]);
    assert.equal(derive([], details).length, 0);
  } finally {
    Reflect.deleteProperty(globalThis, "localStorage");
  }
});
