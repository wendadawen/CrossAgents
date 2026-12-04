import assert from "node:assert/strict";
import { existsSync, readFileSync, statSync } from "node:fs";
import { registerHooks } from "node:module";
import { dirname, resolve as resolvePath } from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import ts from "typescript";
import type { Event as HubEvent } from "@bindings/Event";
import type { RunDetail } from "@bindings/RunDetail";
import type { ToolLifecycle } from "@bindings/ToolLifecycle";
import type { ToolCall } from "./toolcall.ts";
import type { Transcript } from "@bindings/Transcript";

const srcDir = resolvePath(dirname(fileURLToPath(import.meta.url)), "..");
const bindingsDir = resolvePath(srcDir, "../../packages/protocol/bindings");

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith("@bindings/")) {
      const target = resolvePath(bindingsDir, `${specifier.slice("@bindings/".length)}.ts`);
      return { url: pathToFileURL(target).href, shortCircuit: true };
    }
    if ((specifier.startsWith("./") || specifier.startsWith("../")) && context.parentURL?.startsWith("file:")) {
      const parentDir = dirname(fileURLToPath(context.parentURL));
      for (const suffix of ["", ".ts", ".tsx", "/index.ts", "/index.tsx"]) {
        const candidate = resolvePath(parentDir, `${specifier}${suffix}`);
        if (existsSync(candidate) && statSync(candidate).isFile()) {
          return { url: pathToFileURL(candidate).href, shortCircuit: true };
        }
      }
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (url.startsWith("file:") && (url.endsWith(".svg") || url.endsWith(".css"))) {
      return { format: "module", source: "export default '';", shortCircuit: true };
    }
    if (url.startsWith("file:") && url.endsWith(".tsx")) {
      const source = readFileSync(fileURLToPath(url), "utf8");
      const out = ts.transpileModule(source, {
        compilerOptions: {
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
          jsx: ts.JsxEmit.ReactJSX,
        },
      });
      return { format: "module", source: out.outputText, shortCircuit: true };
    }
    return nextLoad(url, context);
  },
});

Object.assign(globalThis, { __BUILD__: { dev: false }, __MOCK__: false });

const { applyEvent, toolCallNeedsDetail } = await import("../state/session.ts");
const { turnsOf } = await import("./transcriptFold.ts");
const { quietBaseline } = await import("../features/session/liveTurnModel.ts");
const { noteTurn, pulseKnown } = await import("../state/activity.ts");
const { foldRunTreeEvent, runIdFromEvent } = await import("../state/runTree.ts");
const { noteKnownSeq } = await import("../hubEvents.ts");
const { api } = await import("../api.ts");
const { loadToolCallDetail } = await import("../state/toolDetail.ts");

type Turn = ReturnType<typeof turnsOf>[number];
type TurnFixture = Omit<Turn, "started_at"> & { started_at: string | null };
const acceptedAt = "2026-12-01T00:00:00Z";

function makeTranscript(turns: TurnFixture[] = [], lastSeq = 10): Transcript {
  const t: Transcript = {
    agent: {
      id: "agent-1", name: "Nova", name_source: "chosen", plugin: "codex", driver: null, model: "gpt-5",
      home: "/repo", cwd: "/repo", config: {}, status: "running", created_at: acceptedAt, updated_at: acceptedAt, topic: null, archived_at: null,
    },
    driver: "codex-native", capabilities: null, delivery: { state: "turn", queued: 0 },
    entries: [], messages: [], pending: [], active_turn: null, early_steer_reads: [], usage: null, team: [], last_seq: lastSeq,
  };
  let seq = 0;
  for (const fixture of turns) {
    const accepted_seq = ++seq;
    const { message_id, started_at } = fixture;
    t.entries.push({ kind: "receipt", seq, at: acceptedAt, message_id });
    t.messages.push({ accepted_seq, accepted_at: acceptedAt, message_id, input: "hello", from: null, execution_seq: started_at ? seq + 1 : null });
    if (started_at) t.entries.push({ ...fixture, kind: "turn", seq: ++seq, started_at });
  }
  return t;
}

function makeTurn(messageId: string, overrides: Partial<TurnFixture> = {}): TurnFixture {
  return { seq: 1, message_id: messageId, started_at: null, completed_at: null, stop_reason: null, items: [], ...overrides };
}

function makeEvent(seq: number, tsStr: string, type: HubEvent["type"], data: Record<string, unknown>): HubEvent {
  return { seq, id: `ev-${seq}`, ts: tsStr, schema: 1, type, data } as unknown as HubEvent;
}

const key = (message_id: string, vendor_call_id: string, agent_id = "agent-1", session_instance_id = "session-1") => ({ agent_id, message_id, vendor_call_id, session_instance_id });
const running: ToolLifecycle = { state: "running" };
const success: ToolLifecycle = { state: "terminal", outcome: { kind: "succeeded", evidence: { source: "vendor_completed", driver: "codex-native" } } };
const failure: ToolLifecycle = { state: "terminal", outcome: { kind: "failed", evidence: { source: "vendor_exit", driver: "codex-native", code: 7 } } };
function observation(seq: number, ts: string, callKey: ReturnType<typeof key>, data: Partial<Extract<HubEvent, { type: "agent.tool_observed" }>["data"]>): HubEvent {
  return makeEvent(seq, ts, "agent.tool_observed", { id: callKey.agent_id, key: callKey, started: false, title: null, kind: null, lifecycle: null, output_delta: null, detail_snapshot: null, ...data });
}
function detailCall(agent: string, turn: string, id: string): ToolCall {
  return { type: "tool_call", key: key(turn, id, agent), tool_call_id: id, title: "ls", kind: "execute", lifecycle: success, has_detail: true };
}

test("applyEvent advances turn.last_output_at across turn_started, output, and tool events", () => {
  let t = makeTranscript([makeTurn("m1")], 10);
  t = applyEvent(t, makeEvent(11, "2026-12-01T00:01:00Z", "agent.turn_started", { id: "agent-1", message_id: "m1" }));
  assert.equal(turnsOf(t)[0].started_at, "2026-12-01T00:01:00Z");
  assert.equal(turnsOf(t)[0].last_output_at, "2026-12-01T00:01:00Z");

  t = applyEvent(t, makeEvent(12, "2026-12-01T00:01:15Z", "agent.output", { id: "agent-1", stream: "text", text: "hi" }));
  assert.equal(turnsOf(t)[0].last_output_at, "2026-12-01T00:01:15Z");

  t = applyEvent(t, observation(13, "2026-12-01T00:01:30Z", key("m1", "tc-1"), { title: "ls", kind: "execute", started: true, lifecycle: running }));
  assert.equal(turnsOf(t)[0].last_output_at, "2026-12-01T00:01:30Z");

  t = applyEvent(t, observation(14, "2026-12-01T00:01:45Z", key("m1", "tc-1"), { output_delta: "a.txt\n" }));
  assert.equal(turnsOf(t)[0].last_output_at, "2026-12-01T00:01:45Z");

  t = applyEvent(t, observation(15, "2026-12-01T00:02:00Z", key("m1", "tc-1"), { title: null, lifecycle: success }));
  assert.equal(turnsOf(t)[0].last_output_at, "2026-12-01T00:02:00Z");

  t = applyEvent(t, observation(16, "2026-12-01T00:02:10Z", key("m1", "tc-1"), { detail_snapshot: { exit_code: 0, changes: [] } }));
  assert.equal(turnsOf(t)[0].last_output_at, "2026-12-01T00:02:10Z");
});

test("output and tools before a new execution anchor belong only to the last started turn", () => {
  const completed = makeTurn("m0", { started_at: "2026-12-01T00:00:01Z", completed_at: "2026-12-01T00:00:10Z", stop_reason: "end_turn" });
  const pending = makeTurn("m1");
  let t = makeTranscript([completed, pending], 20);
  t = applyEvent(t, makeEvent(21, "2026-12-01T00:00:20Z", "agent.output", { id: "agent-1", stream: "text", text: "late reply" }));
  assert.equal(turnsOf(t).length, 1);
  assert.deepEqual(turnsOf(t)[0].items, [{ type: "output", stream: "text", text: "late reply" }]);
  assert.equal(t.messages[1].execution_seq, null);
  assert.equal(t.last_seq, 21);
  let fresh = makeTranscript([makeTurn("m-new")], 30);
  fresh = applyEvent(fresh, observation(31, "2026-12-01T00:01:00Z", key("m-new", "tc-early"), { title: "Read", kind: "read", started: true, lifecycle: running }));
  assert.equal(turnsOf(fresh).length, 0);
  assert.equal(fresh.messages[0].execution_seq, null);
});

test("output with no execution anchor is ignored as in the Hub", () => {
  const t = makeTranscript([], 40);
  const next = applyEvent(t, makeEvent(41, "2026-12-01T00:02:00Z", "agent.output", { id: "agent-1", stream: "text", text: "orphan" }));
  assert.deepEqual(next.entries, []);
  assert.equal(next.last_seq, 41);
});

test("applyEvent folds work.updated team list when work_id matches", () => {
  const t = { ...makeTranscript([], 50), work_id: "work-1", team: ["a1"] } as Transcript;
  const next = applyEvent(
    t,
    makeEvent(51, "2026-12-01T00:03:00Z", "work.updated", {
      work: {
        id: "work-1",
        title: "Team",
        repo: "/repo",
        lead: "agent-1",
        team: ["a1", "a2"],
        team_permission: null,
        created_at: "2026-12-01T00:00:00Z",
        updated_at: "2026-12-01T00:03:00Z",
      },
    }),
  );
  assert.deepEqual(next.team, ["a1", "a2"]);
  assert.equal(next.last_seq, 51);
});

test("quietBaseline derives baseline from last_output_at ?? started_at and only falls back to pulseAt", () => {
  const tStart = "2026-12-01T00:00:00Z";
  const tOut = "2026-12-01T00:02:00Z";
  assert.equal(quietBaseline({ lastOutputAt: tOut, since: tStart, pulseAt: 999 }), Date.parse(tOut));
  assert.equal(quietBaseline({ lastOutputAt: undefined, since: tStart, pulseAt: 999 }), Date.parse(tStart));
  assert.equal(quietBaseline({ lastOutputAt: undefined, since: undefined, pulseAt: 999 }), 999);
  assert.equal(quietBaseline({}), undefined);
});

test("toolCallNeedsDetail detects slimmed tool calls without detail or output", () => {
  assert.equal(
    toolCallNeedsDetail({ type: "tool_call", tool_call_id: "1", title: "ls", kind: "execute", key: key("turn", "1"), lifecycle: success, has_detail: true }),
    true,
  );
  assert.equal(
    toolCallNeedsDetail({
      type: "tool_call",
      tool_call_id: "1",
      title: "ls",
      kind: "execute",
      key: key("turn", "1"), lifecycle: success,
      has_detail: true,
      detail: { command: "ls", changes: [] },
    }),
    false,
  );
});

test("lazy detail requests and cache are isolated by agent, turn and tool call", async () => {
  const requests: string[] = [];
  const originalFetch = globalThis.fetch;
  globalThis.fetch = (async (input: RequestInfo | URL) => {
    const path = String(input);
    requests.push(path);
    const url = new URL(path, "http://hub");
    const [, agentId, messageId, toolCallId] = url.pathname.match(/^\/v1\/agents\/([^/]+)\/turns\/([^/]+)\/tools\/([^/]+)$/)!;
    assert.equal(url.searchParams.get("target"), "key");
    assert.equal(url.searchParams.get("session_instance_id"), "session-1");
    return new Response(JSON.stringify({
      message_id: messageId,
      tool_call_id: decodeURIComponent(toolCallId),
      key: key(messageId, decodeURIComponent(toolCallId), agentId), lifecycle: success,
      output: `${agentId}/${messageId}`,
    }), { status: 200 });
  }) as typeof fetch;
  try {
    const callId = "same/tool id";
    const first = loadToolCallDetail("detail-a", "turn-1", detailCall("detail-a", "turn-1", callId));
    assert.equal(loadToolCallDetail("detail-a", "turn-1", detailCall("detail-a", "turn-1", callId)), first);
    const second = loadToolCallDetail("detail-a", "turn-2", detailCall("detail-a", "turn-2", callId));
    const otherAgent = loadToolCallDetail("detail-b", "turn-1", detailCall("detail-b", "turn-1", callId));
    const results = await Promise.all([first, second, otherAgent]);
    assert.deepEqual(results.map((response) => response.output), ["detail-a/turn-1", "detail-a/turn-2", "detail-b/turn-1"]);
    assert.deepEqual(requests, [
      "/v1/agents/detail-a/turns/turn-1/tools/same%2Ftool%20id?target=key&session_instance_id=session-1",
      "/v1/agents/detail-a/turns/turn-2/tools/same%2Ftool%20id?target=key&session_instance_id=session-1",
      "/v1/agents/detail-b/turns/turn-1/tools/same%2Ftool%20id?target=key&session_instance_id=session-1",
    ]);
    assert.deepEqual(await loadToolCallDetail("detail-a", "turn-1", detailCall("detail-a", "turn-1", callId)), results[0]);
    assert.deepEqual(await loadToolCallDetail("detail-a", "turn-2", detailCall("detail-a", "turn-2", callId)), results[1]);
    assert.equal(requests.length, 3);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("a lazy detail response for the wrong turn is rejected and never cached", async () => {
  const originalFetch = globalThis.fetch;
  let requests = 0;
  globalThis.fetch = (async () => new Response(JSON.stringify({
    message_id: ++requests === 1 ? "wrong-turn" : "wanted-turn",
    tool_call_id: "tool", key: key("wanted-turn", "tool", "mismatch-agent"), lifecycle: success,
    output: "result",
  }), { status: 200 })) as typeof fetch;
  try {
    await assert.rejects(loadToolCallDetail("mismatch-agent", "wanted-turn", detailCall("mismatch-agent", "wanted-turn", "tool")), /工具详情与当前调用不匹配/);
    assert.equal((await loadToolCallDetail("mismatch-agent", "wanted-turn", detailCall("mismatch-agent", "wanted-turn", "tool"))).message_id, "wanted-turn");
    assert.equal(requests, 2);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("lazy detail rejects another session and contradictory lifecycle on the same local route", async () => {
  const originalFetch = globalThis.fetch;
  const current = detailCall("strong-agent", "same-turn", "same-id");
  let requests = 0;
  globalThis.fetch = (async () => {
    requests++;
    const responseKey = requests === 1 ? key("same-turn", "same-id", "strong-agent", "other-session") : current.key;
    return new Response(JSON.stringify({ message_id: "same-turn", tool_call_id: "same-id", key: responseKey, lifecycle: requests === 2 ? failure : success, output: "detail" }), { status: 200 });
  }) as typeof fetch;
  try {
    await assert.rejects(loadToolCallDetail("strong-agent", "same-turn", current), /工具详情与当前调用不匹配/);
    await assert.rejects(loadToolCallDetail("strong-agent", "same-turn", current), /工具详情与当前调用不匹配/);
    assert.equal((await loadToolCallDetail("strong-agent", "same-turn", current)).output, "detail");
    assert.equal(requests, 3);
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test("runTree helpers resolve affected run_id and fold status/task changes", () => {
  const eStatus = makeEvent(1, "2026-12-01T00:00:00Z", "task.status_changed", {
    run_id: "run-1",
    id: "task-1",
    key: "t1",
    from: "queued",
    to: "running",
    assignee: "a2",
  });
  assert.equal(runIdFromEvent(eStatus), "run-1");

  const list = [
    {
      run: { id: "run-1", status: "running", note: null, created_at: "2026-12-01T00:00:00Z" },
      tasks: [{ id: "task-1", status: "queued", assignee: null }],
    },
  ] as unknown as RunDetail[];
  const updated = foldRunTreeEvent(list, eStatus);
  assert.equal(updated[0].tasks[0].status, "running");
  assert.equal(updated[0].tasks[0].assignee, "a2");

  const eDel = makeEvent(2, "2026-12-01T00:01:00Z", "run.deleted", { run_id: "run-1" });
  assert.equal(foldRunTreeEvent(updated, eDel).length, 0);
});

test("noteTurn preserves server lastOutputAt baseline instead of resetting to Date.now()", () => {
  const since = Date.parse("2026-12-01T00:00:00Z");
  const lastOut = Date.parse("2026-12-01T00:01:00Z");
  noteTurn("agent-pulse-test", "pulse-turn", since, [], lastOut);
  assert.equal(pulseKnown("agent-pulse-test"), true);
  noteKnownSeq(100);
});

test("api.transcript defaults to slim=true and limit=30 when pagination is omitted", async () => {
  const urls: string[] = [];
  const origFetch = globalThis.fetch;
  globalThis.fetch = (async (input: RequestInfo | URL) => {
    urls.push(String(input));
    return new Response("{}", { status: 200 });
  }) as typeof fetch;
  try {
    await api.transcript("a1");
    await api.transcript("a1", { limit: 50 });
    await api.transcript("a1", { before: 42 });
    await api.transcript("a1", { limit: 10, slim: false });
    await api.transcript("a1", { all: true, slim: false });
  } finally {
    globalThis.fetch = origFetch;
  }
  assert.equal(urls[0], "/v1/agents/a1/transcript?limit=30&slim=true");
  assert.equal(urls[1], "/v1/agents/a1/transcript?limit=50&slim=true");
  assert.equal(urls[2], "/v1/agents/a1/transcript?before=42&slim=true");
  assert.equal(urls[3], "/v1/agents/a1/transcript?limit=10");
  assert.equal(urls[4], "/v1/agents/a1/transcript");
});

test("command detail updates retain earlier command metadata, output and exit code", () => {
  let t = makeTranscript([makeTurn("command-turn", { started_at: acceptedAt })]);
  const ts = "2026-12-01T00:01:00Z";
  const callKey = key("command-turn", "command-1");
  t = applyEvent(t, observation(11, ts, callKey, { title: "Run", kind: "execute", started: true, lifecycle: running }));
  t = applyEvent(t, observation(12, ts, callKey, { detail_snapshot: { command: "printf command-log", cwd: "/repo", changes: [] } }));
  t = applyEvent(t, observation(13, ts, callKey, { output_delta: "command-log" }));
  t = applyEvent(t, observation(14, ts, callKey, { detail_snapshot: { exit_code: 7, duration_ms: 25, changes: [] } }));
  t = applyEvent(t, observation(15, ts, callKey, { title: "Finished", lifecycle: failure }));
  assert.deepEqual(turnsOf(t)[0].items[0], {
    type: "tool_call", tool_call_id: "command-1", title: "printf command-log", kind: "execute", key: callKey, lifecycle: failure,
    output: "command-log", detail: { command: "printf command-log", cwd: "/repo", exit_code: 7, duration_ms: 25, changes: [] },
  });
});
