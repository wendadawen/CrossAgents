import assert from "node:assert/strict";
import { test } from "node:test";
import type { SessionSearchHit } from "@bindings/SessionSearchHit";
import { contentRows, dropMoves, groupRows, markParts, ownChatDir, rowMatches, searchTerms, type ListRow } from "./sidebarTree.ts";

const row = (id: string, fields: Partial<ListRow> = {}): ListRow => ({
  kind: "agent",
  id,
  title: id,
  project: "",
  projectKey: "",
  searchText: "",
  machineKey: "centre",
  pin: "s:" + id,
  ...fields,
});
const hit = (agent_id: string, fields: Partial<SessionSearchHit> = {}): SessionSearchHit => ({
  agent_id,
  agent_name: agent_id,
  topic: null,
  cwd: "/repo",
  archived: false,
  message_id: "m-" + agent_id,
  role: "user",
  snippet: "about OAuth",
  ts: "2026-11-01T00:00:00Z",
  seq: 1,
  ...fields,
});

test("search keeps rows whose title, project or extra words hold every term, on the chosen machine", () => {
  const r = row("a", { title: "评测分数排查", project: "notes", searchText: "Claude Opus", machineKey: "pc" });
  assert.ok(rowMatches(r, ""));
  assert.ok(rowMatches(r, "  评测 "));
  assert.ok(rowMatches(r, "NOTES opus"));
  assert.ok(!rowMatches(r, "notes gemini"));
  assert.ok(rowMatches(r, "", "pc"));
  assert.ok(!rowMatches(r, "", "centre"));
  assert.deepEqual(searchTerms("  OAuth   Token "), ["oauth", "token"]);
});

test("pinned rows leave their project; projects keep the order of their newest row", () => {
  const rows = [
    row("a", { project: "web", projectKey: "/w" }),
    row("b"),
    row("c", { project: "web", projectKey: "/w" }),
    row("d", { project: "api", projectKey: "/a" }),
  ];
  const groups = groupRows(rows, new Set(["s:c"]));
  assert.deepEqual(groups.pinned.map((r) => r.id), ["c"]);
  assert.deepEqual(
    groups.projects.map((g) => [g.key, g.name, g.rows.map((r) => r.id)]),
    [
      ["/w", "web", ["a"]],
      ["", "", ["b"]],
      ["/a", "api", ["d"]],
    ],
  );
});

test("content rows: one per conversation, no topic hits, none for rows the titles already show", () => {
  const rows = contentRows(
    [
      hit("a", { role: "topic" }),
      hit("b", { topic: " 登录重构 ", snippet: "first" }),
      hit("b", { snippet: "second" }),
      hit("c", { archived: true, message_id: null }),
      hit("d"),
    ],
    new Set(["d"]),
  );
  assert.deepEqual(rows, [
    { agentId: "b", title: "登录重构", snippet: "first", archived: false, messageId: "m-b" },
    { agentId: "c", title: "c", snippet: "about OAuth", archived: true, messageId: null },
  ]);
});

test("a snippet marks every term, ignoring case, longest first", () => {
  assert.deepEqual(markParts("Use OAuth or oauth2", ["oauth"]), [
    { text: "Use ", hit: false },
    { text: "OAuth", hit: true },
    { text: " or ", hit: false },
    { text: "oauth", hit: true },
    { text: "2", hit: false },
  ]);
  assert.deepEqual(markParts("oauth2 flow", ["oauth", "oauth2"]), [
    { text: "oauth2", hit: true },
    { text: " flow", hit: false },
  ]);
  assert.deepEqual(markParts("nothing here", []), [{ text: "nothing here", hit: false }]);
  assert.deepEqual(markParts("", ["x"]), []);
});

test("only conversations move by dragging, and never into their own group", () => {
  assert.ok(dropMoves(row("a", { projectKey: "/w" }), "/a"));
  assert.ok(dropMoves(row("a", { projectKey: "/w" }), ""));
  assert.ok(!dropMoves(row("a", { projectKey: "/w" }), "/w"));
  assert.ok(!dropMoves(row("g", { kind: "work", projectKey: "/w" }), "/a"));
});

test("a conversation leaving its project goes to its own directory under the hub home", () => {
  assert.equal(ownChatDir("/Users/me/.crossagents", "abc"), "/Users/me/.crossagents/chats/abc");
  assert.equal(ownChatDir("/Users/me/.crossagents/", "abc"), "/Users/me/.crossagents/chats/abc");
  assert.equal(ownChatDir("C:\\Users\\me\\.crossagents", "abc"), "C:\\Users\\me\\.crossagents\\chats\\abc");
});
