import assert from "node:assert/strict";
import { test } from "node:test";
import type { SessionSearchHit } from "@bindings/SessionSearchHit";
import { contentRows, markParts, ownChatDir, searchTerms } from "./sidebarTree.ts";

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

test("searchTerms splits and lowercases non-empty query terms", () => {
  assert.deepEqual(searchTerms("  OAuth   Token "), ["oauth", "token"]);
  assert.deepEqual(searchTerms("   "), []);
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

test("a conversation leaving its project goes to its own directory under the hub home", () => {
  assert.equal(ownChatDir("/Users/me/.crossagents", "abc"), "/Users/me/.crossagents/chats/abc");
  assert.equal(ownChatDir("/Users/me/.crossagents/", "abc"), "/Users/me/.crossagents/chats/abc");
  assert.equal(ownChatDir("C:\\Users\\me\\.crossagents", "abc"), "C:\\Users\\me\\.crossagents\\chats\\abc");
});
