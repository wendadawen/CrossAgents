import assert from "node:assert/strict";
import { test } from "node:test";
import { featureOf, needsShellHeader, redirectOf, screenOf, showsDetail } from "./routes.ts";

const all = { git: true, lessons: true, work: true };

test("#/todos goes to the list; pages the hub lacks go to the list too", () => {
  assert.deepEqual(redirectOf(["todos"], all), []);
  assert.deepEqual(redirectOf(["git"], { ...all, git: false }), []);
  assert.deepEqual(redirectOf(["work", "w1"], { ...all, work: false }), []);
  assert.deepEqual(redirectOf(["lessons"], { ...all, lessons: false }), []);
  assert.deepEqual(redirectOf(["settings", "git"], { ...all, git: false }), []);
  assert.equal(redirectOf(["settings", "git"], all), null);
  assert.equal(featureOf(["s", "a"]), null);
});

test("the pages that moved into 设置 redirect there, keeping what follows", () => {
  const none = { git: false, lessons: false, work: false };
  for (const page of ["usage", "extensions", "nodes"]) assert.deepEqual(redirectOf([page], none), ["settings", page]);
  assert.deepEqual(redirectOf(["git", "/repo"], all), ["settings", "git", "/repo"]);
  assert.deepEqual(redirectOf(["extensions", "standup"], all), ["settings", "extensions", "standup"]);
  assert.equal(redirectOf(["settings", "usage"], all), null);
});

test("the removed 工作区 overview and 偏好 pages land on the list / 设置", () => {
  assert.deepEqual(redirectOf(["w", "%2Frepo"], all), []);
  assert.deepEqual(redirectOf(["expertise"], all), ["settings"]);
  assert.deepEqual(redirectOf(["settings", "expertise"], all), ["settings"]);
});

test("narrow: the list is the root, everything else is a pushed screen", () => {
  assert.equal(screenOf([]), "list");
  assert.equal(screenOf(["todos"]), "list");
  assert.equal(screenOf(["s", "a1"]), "main");
  assert.equal(screenOf(["settings", "usage"]), "main");
  assert.equal(screenOf(["settings"]), "main");
});

test("the settings root keeps the settings list; a sub-page is the detail", () => {
  assert.equal(showsDetail(["settings"]), false);
  assert.equal(showsDetail(["settings", "about"]), true);
  assert.equal(showsDetail(["settings", "git"]), true);
});

test("pages without a header of their own get the shell's", () => {
  assert.deepEqual(needsShellHeader(["new"]), { title: "新对话" });
  assert.equal(needsShellHeader(["settings", "git"]), null);
  assert.equal(needsShellHeader(["s", "a"]), null);
  assert.equal(needsShellHeader(["ext", "x", "y"]), null);
});
