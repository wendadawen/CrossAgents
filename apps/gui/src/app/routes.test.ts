import assert from "node:assert/strict";
import { test } from "node:test";
import { featureOf, needsShellHeader, redirectOf, screenOf, showsDetail } from "./routes.ts";

const all = { git: true, work: true };

test("pages the hub lacks go to the list", () => {
  assert.deepEqual(redirectOf(["git"], { ...all, git: false }), []);
  assert.deepEqual(redirectOf(["work", "w1"], { ...all, work: false }), []);
  assert.deepEqual(redirectOf(["settings", "git"], { ...all, git: false }), []);
  assert.equal(redirectOf(["settings", "git"], all), null);
  assert.equal(featureOf(["s", "a"]), null);
});

test("narrow: the list is the root, everything else is a pushed screen", () => {
  assert.equal(screenOf([]), "list");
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
