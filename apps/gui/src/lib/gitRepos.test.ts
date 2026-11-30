import assert from "node:assert/strict";
import { test } from "node:test";
import { isInternalPath, pickProject, projectRepos, repoOptions, samePath } from "./gitRepos.ts";

test("internal CrossAgents directories are recognised under any home directory", () => {
  assert.equal(isInternalPath("/Users/someone/.crossagents/chats/3f2a-uuid"), true);
  assert.equal(isInternalPath("/home/x/.crossagents/worktrees/abc/integration"), true);
  assert.equal(isInternalPath("C:\\Users\\x\\.crossagents\\worktrees\\abc\\integration"), true);
  assert.equal(isInternalPath("/Users/someone/code/app"), false);
  assert.equal(isInternalPath("/Users/someone/code/.crossagents-notes/app"), false);
});

test("projectRepos drops internal directories and duplicates, keeping order", () => {
  const got = projectRepos([
    "/Users/a/.crossagents/chats/u1",
    "/Users/a/code/app",
    "/Users/a/.crossagents/worktrees/w1/integration",
    "/Users/a/code/app/",
    "",
    "/Users/a/code/lib",
  ]);
  assert.deepEqual(got, ["/Users/a/code/app", "/Users/a/code/lib"]);
});

test("projectRepos of only internal directories is empty", () => {
  assert.deepEqual(projectRepos(["/Users/a/.crossagents/chats/u1"]), []);
});

test("pickProject keeps a real picked project and falls back to the first real one otherwise", () => {
  const repos = ["/Users/a/code/app", "/Users/a/code/lib"];
  assert.equal(pickProject("/Users/a/code/lib", repos), "/Users/a/code/lib");
  assert.equal(pickProject("/Users/a/.crossagents/chats/u1", repos), "/Users/a/code/app");
  assert.equal(pickProject(undefined, repos), "/Users/a/code/app");
  assert.equal(pickProject(undefined, []), undefined);
  assert.equal(pickProject("/Users/a/.crossagents/worktrees/w/integration", []), undefined);
});

test("repoOptions labels a project by its last directory name", () => {
  assert.deepEqual(repoOptions(["/Users/a/code/app", "/Users/a/code/lib/"]), [
    { path: "/Users/a/code/app", label: "app" },
    { path: "/Users/a/code/lib/", label: "lib" },
  ]);
});

test("repoOptions adds the parent directory when two projects share a name", () => {
  assert.deepEqual(repoOptions(["/Users/a/work/app", "/Users/a/oss/app", "/Users/a/code/lib"]), [
    { path: "/Users/a/work/app", label: "work/app" },
    { path: "/Users/a/oss/app", label: "oss/app" },
    { path: "/Users/a/code/lib", label: "lib" },
  ]);
});

test("repoOptions keeps lengthening until the colliding labels differ", () => {
  assert.deepEqual(repoOptions(["/x/a/app", "/y/a/app"]), [
    { path: "/x/a/app", label: "x/a/app" },
    { path: "/y/a/app", label: "y/a/app" },
  ]);
});

test("samePath ignores case, slashes and trailing slashes", () => {
  assert.equal(samePath("C:\\Code\\App\\", "c:/code/app"), true);
  assert.equal(samePath("/a/b", "/a/c"), false);
});
