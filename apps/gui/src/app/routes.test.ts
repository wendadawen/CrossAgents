import assert from "node:assert/strict";
import { test } from "node:test";
import { featureOf, needsShellHeader, redirectOf, screenOf, showsDetail } from "./routes.ts";

const all = { git: true, lessons: true, work: true };

test("#/todos goes to the list; pages the hub lacks go to the list too", () => {
  assert.deepEqual(redirectOf(["todos"], all), []);
  assert.deepEqual(redirectOf(["git"], { ...all, git: false }), []);
  assert.deepEqual(redirectOf(["work", "w1"], { ...all, work: false }), []);
  assert.deepEqual(redirectOf(["lessons"], { ...all, lessons: false }), []);
  assert.equal(redirectOf(["git"], all), null);
  assert.equal(redirectOf(["usage"], { git: false, lessons: false, work: false }), null);
  assert.equal(featureOf(["s", "a"]), null);
});

test("narrow: the list is the root, everything else is a pushed screen", () => {
  assert.equal(screenOf([]), "list");
  assert.equal(screenOf(["todos"]), "list");
  assert.equal(screenOf(["s", "a1"]), "main");
  assert.equal(screenOf(["usage"]), "main");
  assert.equal(screenOf(["settings"]), "main");
});

test("the settings root keeps the settings list; a sub-page is the detail", () => {
  assert.equal(showsDetail(["settings"]), false);
  assert.equal(showsDetail(["settings", "about"]), true);
  assert.equal(showsDetail(["usage"]), true);
});

test("pages without a header of their own get the shell's", () => {
  assert.deepEqual(needsShellHeader(["usage"]), { title: "用量" });
  assert.deepEqual(needsShellHeader(["git"]), { title: "工具" });
  assert.equal(needsShellHeader(["expertise"]), null);
  assert.equal(needsShellHeader(["s", "a"]), null);
  assert.equal(needsShellHeader(["extensions", "x"]), null);
});
