import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { hubRequest, waitUntil } from "./harness.mjs";

const graph = "document.querySelector('.tool-body-graph')";
const option = subject => `[...(${graph}?.querySelectorAll('[role="option"]') ?? [])].find(row => row.title.split('\\n')[0] === ${JSON.stringify(subject)})`;

function fixtureRepository(hub, suffix) {
  const cwd = join(hub.home, `commit-graph-${suffix}`);
  mkdirSync(cwd);
  const git = (...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  git("init", "-b", "main");
  git("config", "user.name", "Graph E2E");
  git("config", "user.email", "graph-e2e@example.invalid");
  writeFileSync(join(cwd, "graph-main.txt"), "base content\n");
  git("add", ".");
  git("commit", "-m", "Graph base");
  git("checkout", "-b", "feature/graph");
  writeFileSync(join(cwd, "graph-feature.txt"), "feature from commit\n");
  git("add", ".");
  git("commit", "-m", "Graph feature");
  git("checkout", "main");
  writeFileSync(join(cwd, "graph-main.txt"), "main from commit\n");
  git("add", ".");
  git("commit", "-m", "Graph main");
  git("merge", "--no-ff", "-m", "Graph merge", "feature/graph");
  return cwd;
}

/** A real Git history through both Hub graph/diff routes and the shared GUI tool. */
export async function verifyCommitGraph(page, hub, consoleErrors = []) {
  const suffix = randomUUID().slice(0, 16);
  const cwd = fixtureRepository(hub, suffix);
  const call = async (method, path, body) => {
    const r = await hubRequest(hub.port, method, path, { token: hub.token, body });
    assert.ok(r.status >= 200 && r.status < 300, `${method} ${path}: ${r.status} ${r.text}`);
    return r.text ? r.json() : undefined;
  };
  const ready = (expr, label) => waitUntil(page, expr, label, 10_000, consoleErrors);
  const check = async (hash, rowKey, internalBranch) => {
    await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
    const current = `[data-row-key="${rowKey}"] [aria-current="page"]`;
    const toggle = "document.querySelector('.topbar button[aria-label=\"工具与浏览器\"]')";
    await ready(`!!document.querySelector(${JSON.stringify(current)}) && !!${toggle}`, "Graph conversation loaded");
    await page.evaluate(`if (${toggle}.getAttribute('aria-pressed') !== 'true') ${toggle}.click()`);
    const tab = "document.querySelector('.tool-head [data-tab=\"graph\"] [role=\"tab\"]')";
    await ready(`!!${tab}`, "Commit graph tool is available");
    await page.evaluate(`if (${tab}.getAttribute('aria-selected') !== 'true') ${tab}.click()`);
    await ready(`(${graph}?.querySelectorAll('[role="option"]').length === 4) && !!(${option("Graph merge")})`, "All four real Git commits are rendered");
    const controls = await page.evaluate(`[...${graph}.querySelectorAll('button:not([role="option"])')].map(button => button.textContent.trim())`);
    for (const label of ["提交", "对话轮次", "本轮差异"]) {
      assert.ok(!controls.includes(label), `Removed graph view control remains: ${label}`);
    }
    assert.equal(await page.evaluate(`${graph}.querySelectorAll('[role="listbox"]').length`), 1);
    assert.ok(await page.evaluate(`(${option("Graph merge")}).querySelectorAll('svg path').length >= 2`), "Merge row draws its parent lanes");
    assert.equal(await page.evaluate(`${graph}.querySelectorAll('.diff-file').length`), 0);
    if (internalBranch) {
      assert.ok(await page.evaluate(`${graph}.innerText.includes('本轮分支')`), "Run branch has a semantic label");
      assert.equal(await page.evaluate(`${graph}.innerText.includes(${JSON.stringify(internalBranch)})`), false, "Internal run branch is not duplicated in visible labels");
    }

    const select = async (subject, path, expected, removed) => {
      const row = option(subject);
      await page.evaluate(`(${row}).click()`);
      const file = `${graph}.querySelector(${JSON.stringify(`.diff-file[data-path="${path}"]`)})`;
      await ready(`(${row})?.getAttribute('aria-selected') === 'true' && ${file}?.innerText.includes(${JSON.stringify(expected)})`, `Actual file diff for ${subject}`);
      assert.equal(await page.evaluate(`${graph}.querySelectorAll('.diff-file').length`), 1);
      if (removed) assert.ok(await page.evaluate(`${file}.innerText.includes(${JSON.stringify(removed)})`), "Diff includes removed content");
    };
    // The merge diff is against its first parent: only the feature file is added.
    await select("Graph merge", "graph-feature.txt", "feature from commit");
    await select("Graph main", "graph-main.txt", "main from commit", "base content");
    assert.equal(await page.evaluate(`!!${graph}.querySelector('.diff-file[data-path="graph-feature.txt"]')`), false, "Switching commits replaces the previous file diff");
    await page.evaluate(`(${option("Graph main")}).click()`);
    await ready(`!${graph}.querySelector('[aria-selected="true"]') && !${graph}.querySelector('.diff-file')`, "Deselecting a commit closes its diff");
    assert.equal(await page.evaluate("document.documentElement.scrollWidth > innerWidth"), false, "Commit graph fits the viewport");
    await page.evaluate("document.querySelector('button[aria-label=\"收起工具列\"]').click()");
  };

  const solo = await call("POST", "/v1/agents", { name: `Graph solo ${suffix}`, plugin: "claude", cwd });
  await check(`#/s/${solo.id}`, `agent:${solo.id}`);
  const lead = await call("POST", "/v1/team-agents", { name: `Graph lead ${suffix}`, plugin: "claude", cwd });
  const worker = await call("POST", "/v1/team-agents", { name: `Graph worker ${suffix}`, plugin: "claude", cwd });
  const run = await call("POST", "/v1/works", {
    request: "Commit graph regression", planner: lead.id, worker: worker.id,
    team: [worker.id], lead_place: "worktree",
  });
  assert.ok(run.branch, "Real Git team has a run branch");
  try {
    await check(`#/work/${run.work_id}/${run.id}`, `team:${run.work_id}`, run.branch);
  } finally {
    await call("POST", `/v1/runs/${run.id}/cancel`, {});
  }
  console.log("[PASS] Real-Hub commit graph — solo and team, real merge lanes, selected commit file diffs, removed switches");
}
