import assert from "node:assert/strict";
import { test } from "node:test";

import {
  CHAT_RETURN_KEY,
  chatsReturnTarget,
  forgetChatRoute,
  isChatReturnRoute,
  recalledChatRoute,
  rememberChatRoute,
  type Store,
} from "./chatReturn.ts";

function stubStore(): Store & { map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => void map.set(k, v),
    removeItem: (k) => void map.delete(k),
  };
}

test("only the 对话 detail pages are worth coming back to", () => {
  assert.equal(isChatReturnRoute(["s", "a1"]), true);
  assert.equal(isChatReturnRoute(["s", "a1", "m", "m9"]), true);
  assert.equal(isChatReturnRoute(["s", "a1", "questions", "q1"]), true);
  assert.equal(isChatReturnRoute(["w", "ws-key"]), true);
  assert.equal(isChatReturnRoute(["work", "w1"]), true);
  assert.equal(isChatReturnRoute(["work", "w1", "r2"]), true);
  assert.equal(isChatReturnRoute(["runs", "run1"]), true);
  assert.equal(isChatReturnRoute(["runs", "run1", "tasks", "t1"]), true);

  assert.equal(isChatReturnRoute([]), false);
  assert.equal(isChatReturnRoute(["new"]), false);
  assert.equal(isChatReturnRoute(["s"]), false, "a conversation needs its id");
  assert.equal(isChatReturnRoute(["w"]), false);
  assert.equal(isChatReturnRoute(["settings"]), false);
  assert.equal(isChatReturnRoute(["settings", "connection"]), false);
  assert.equal(isChatReturnRoute(["todos"]), false);
  assert.equal(isChatReturnRoute(["nodes", "x"]), false);
});

test("a 对话 page is remembered, and other routes leave the memory alone", () => {
  const store = stubStore();
  forgetChatRoute(store);
  assert.equal(recalledChatRoute(store), null);

  rememberChatRoute(["s", "agent-1"], store);
  rememberChatRoute(["settings"], store);
  rememberChatRoute(["todos"], store);
  rememberChatRoute(["new"], store);
  assert.deepEqual(recalledChatRoute(store), ["s", "agent-1"]);
});

test("the last 对话 page wins over the earlier one", () => {
  const store = stubStore();
  forgetChatRoute(store);
  rememberChatRoute(["s", "a1"], store);
  rememberChatRoute(["work", "w1", "r3"], store);
  assert.deepEqual(recalledChatRoute(store), ["work", "w1", "r3"]);
});

test("the memory survives a reload through storage", () => {
  const store = stubStore();
  forgetChatRoute(store);
  rememberChatRoute(["s", "a7"], store);
  assert.equal(store.map.get(CHAT_RETURN_KEY), JSON.stringify(["s", "a7"]));
  // Simulate a fresh page: the in-memory copy is gone, storage is what is left.
  forgetChatRoute();
  store.map.set(CHAT_RETURN_KEY, JSON.stringify(["s", "a7"]));
  assert.deepEqual(recalledChatRoute(store), ["s", "a7"]);
});

test("damaged or foreign storage values are ignored", () => {
  const store = stubStore();
  forgetChatRoute(store);
  store.map.set(CHAT_RETURN_KEY, "{not json");
  assert.equal(recalledChatRoute(store), null);
  store.map.set(CHAT_RETURN_KEY, JSON.stringify([1, 2]));
  assert.equal(recalledChatRoute(store), null);
  store.map.set(CHAT_RETURN_KEY, JSON.stringify(["settings"]));
  assert.equal(recalledChatRoute(store), null);
});

test("a throwing store does not break remembering or recalling", () => {
  const broken: Store = {
    getItem: () => {
      throw new Error("blocked");
    },
    setItem: () => {
      throw new Error("quota");
    },
    removeItem: () => {
      throw new Error("blocked");
    },
  };
  forgetChatRoute();
  assert.doesNotThrow(() => rememberChatRoute(["s", "a2"], broken));
  assert.deepEqual(recalledChatRoute(broken), ["s", "a2"], "memory still serves this page");
  assert.doesNotThrow(() => forgetChatRoute(broken));
});

test("「对话」 returns to the remembered page, or to the home when there is none", () => {
  assert.deepEqual(chatsReturnTarget(null), []);
  assert.deepEqual(chatsReturnTarget(["s", "a1"]), ["s", "a1"]);
  assert.deepEqual(chatsReturnTarget(["w", "ws"]), ["w", "ws"]);
  assert.deepEqual(chatsReturnTarget(["new"]), [], "the new-session form is never a return target");
});

test("a remembered conversation that no longer exists falls back to the home", () => {
  const exists = (id: string) => id === "alive";
  assert.deepEqual(chatsReturnTarget(["s", "gone"], exists), []);
  assert.deepEqual(chatsReturnTarget(["s", "alive"], exists), ["s", "alive"]);
  // Only conversations are checked; a remembered workspace or run is returned as it is.
  assert.deepEqual(chatsReturnTarget(["w", "gone"], exists), ["w", "gone"]);
});
