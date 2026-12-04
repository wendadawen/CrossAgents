import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { hubRequest, waitUntil } from "./harness.mjs";

/** Real Git checkouts and Hub file scopes are independent of the project name shown by the GUI. */
export async function verifyWorkspaceLabel(page, hub, consoleErrors = []) {
  const suffix = randomUUID().slice(0, 8);
  const repo = join(realpathSync(hub.home), `workspace-label-${suffix}`);
  mkdirSync(repo);
  const git = (...args) => execFileSync("git", args, { cwd: repo, encoding: "utf8" }).trim();
  git("init", "-b", "main");
  git("config", "user.name", "Workspace E2E");
  git("config", "user.email", "workspace-e2e@example.invalid");
  writeFileSync(join(repo, "base.txt"), "base checkout\n");
  git("add", "base.txt");
  git("commit", "-m", "Workspace base");

  const call = async (method, path, body) => {
    const response = await hubRequest(hub.port, method, path, { token: hub.token, body });
    assert.ok(response.status >= 200 && response.status < 300, `${method} ${path}: ${response.status} ${response.text}`);
    return response.text ? response.json() : undefined;
  };
  const ready = (expr, description) => waitUntil(page, expr, description, 10_000, consoleErrors);
  const toggle = `document.querySelector('.topbar button[aria-label="工具与浏览器"]')`;
  const treeRoot = `document.querySelector('[data-testid="file-tree-root"]')`;
  const viewer = `document.querySelector('[data-testid="file-viewer-workspace"]')`;
  const filesTab = `document.querySelector('.tool-head [data-tab="files"] [role="tab"]')`;
  const fileNode = name => `[...document.querySelectorAll('.tool-body-files button.fv-node')].find(row => row.title === ${JSON.stringify(name)})`;
  const open = async (hash, rowKey) => {
    await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
    const current = `[data-row-key="${rowKey}"] [aria-current="page"]`;
    await ready(`location.hash === ${JSON.stringify(hash)} && !!document.querySelector(${JSON.stringify(current)}) && !!${toggle}`, `Workspace conversation ${hash} loaded`);
  };
  const checkViewer = async (name, cwd, marker) => {
    await ready(`${viewer}?.innerText.includes(${JSON.stringify(` · ${name}`)}) && !${viewer}?.innerText.includes(${JSON.stringify(cwd)}) && ${viewer}?.title === ${JSON.stringify(cwd)} && document.querySelector('[role="dialog"][aria-label="文件查看器"]')?.innerText.includes(${JSON.stringify(`Only in ${marker}`)})`, "Standalone file viewer shows the project name and reads the current checkout");
    await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"] button[aria-label="关闭"]').click()`);
    await ready(`!${viewer}`, "Standalone file viewer closed");
  };
  const checkTree = async (name, cwd, marker) => {
    await page.evaluate(`if (${toggle}.getAttribute('aria-pressed') !== 'true') ${toggle}.click()`);
    await ready(`!!${filesTab}`, "File tool is available");
    await page.evaluate(`if (${filesTab}.getAttribute('aria-selected') !== 'true') ${filesTab}.click()`);
    await ready(`${treeRoot}?.innerText === ${JSON.stringify(name)} && ${treeRoot}?.title === ${JSON.stringify(cwd)} && !!(${fileNode(marker)})`, "File tree shows project name and reads the current checkout");
    await page.evaluate(`(${fileNode(marker)}).click()`);
    await ready(`document.querySelector('.tool-body-files')?.innerText.includes(${JSON.stringify(`Only in ${marker}`)})`, "File contents came from the current checkout");
    await page.evaluate(`document.querySelector('.tool-body-files button[aria-label="放大"]').click()`);
    await checkViewer(name, cwd, marker);
    await page.evaluate(`document.querySelector('button[aria-label="收起工具列"]').click()`);
  };

  const lead = await call("POST", "/v1/team-agents", { name: `Label Lead ${suffix}`, plugin: "claude", cwd: repo });
  const worker = await call("POST", "/v1/team-agents", { name: `Label Worker ${suffix}`, plugin: "claude", cwd: repo });
  const run = await call("POST", "/v1/works", { request: "Workspace label regression", planner: lead.id, worker: worker.id, team: [worker.id], lead_place: "worktree" });
  const runPath = `/v1/runs/${run.id}`;
  const integration = (await call("GET", `${runPath}/files/tree?path=`)).root;
  const taskPath = join(dirname(integration), `task-label-${suffix}`);
  const taskBranch = `${run.branch}-label-test`;
  const taskId = randomUUID();
  const markerIntegration = "integration-only.txt";
  const markerTask = "task-only.txt";
  try {
    assert.equal(basename(integration), "integration");
    assert.notEqual(integration, repo);
    writeFileSync(join(integration, markerIntegration), `Only in ${markerIntegration}\n`);
    git("worktree", "add", "-b", taskBranch, taskPath, run.branch);
    writeFileSync(join(taskPath, markerTask), `Only in ${markerTask}\n`);
    // A quiet conversation carrying the same persisted directory placement as a task executor.
    // The fixture uses real Git worktrees and the Hub's existing SQLite persistence boundary,
    // so no external model has to start or alter the checkout under test.
    const taskAgent = await call("POST", "/v1/agents", { name: `Label Agent ${suffix}`, plugin: "claude", cwd: repo });
    const now = new Date().toISOString();
    const task = { id: taskId, run_id: run.id, key: basename(taskPath), title: "Workspace task", spec: { goal: "Test workspace identity" }, assignee: worker.id, worker_template: worker.id, issuer: lead.id, status: "pending", attempts: 0, branch: taskBranch, worktree: taskPath, report: { summary: `[查看任务文件](${markerTask})` }, created_at: now, updated_at: now };
    const db = new DatabaseSync(join(hub.home, "state.db"));
    try {
      db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
      db.prepare("UPDATE agents SET cwd = ? WHERE id = ?").run(taskPath, taskAgent.id);
      db.prepare("INSERT INTO tasks (id, run_id, status, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?, ?)").run(taskId, run.id, task.status, now, now, JSON.stringify(task));
      db.exec("COMMIT");
    } finally {
      db.close();
    }
    const roster = await call("GET", "/v1/agents");
    const persisted = roster.agents.find(agent => agent.id === taskAgent.id);
    assert.equal(persisted.home, repo);
    assert.equal(persisted.cwd, taskPath);
    for (const [scope, root, marker] of [[runPath, integration, markerIntegration], [`${runPath}/tasks/${taskId}`, taskPath, markerTask], [`/v1/agents/${taskAgent.id}`, taskPath, markerTask]]) {
      const tree = await call("GET", `${scope}/files/tree?path=`);
      assert.equal(tree.root, root);
      assert.ok(tree.entries.some(entry => entry.path === marker));
      const file = await call("GET", `${scope}/files/content?path=${marker}`);
      assert.equal(file.abs_path, join(root, marker));
      assert.equal(file.text, `Only in ${marker}\n`);
    }

    await open(`#/work/${run.work_id}/${run.id}`, `team:${run.work_id}`);
    const projectSection = `document.querySelector(${JSON.stringify(`[data-group-key="project:${repo.toLowerCase().replaceAll("\\", "/")}"]`)})`;
    await ready(`${projectSection}?.getAttribute('aria-label') === ${JSON.stringify(basename(repo))}`, "Conversation list groups the round by its real repository");
    await checkTree(basename(repo), integration, markerIntegration);
    await open(`#/work/${run.work_id}/${run.id}/${taskId}`, `team:${run.work_id}`);
    const taskLink = `document.querySelector('[data-task-detail="${taskId}"] button.file-link[title="${markerTask}"]')`;
    await ready(`!!${taskLink}`, "Task detail links to its own checkout file");
    await page.evaluate(`${taskLink}.click()`);
    await checkViewer(basename(repo), taskPath, markerTask);
    await open(`#/s/${taskAgent.id}`, `agent:${taskAgent.id}`);
    await ready(`document.querySelector('.convo .empty p')?.innerText === ${JSON.stringify(basename(repo))}`, "Empty conversation names its project while executing in a task worktree");
    await checkTree(basename(repo), taskPath, markerTask);

    // A person can legitimately name a project integration. It must still be shown verbatim.
    const actualRepo = join(realpathSync(hub.home), `actual-project-${suffix}`, "integration");
    mkdirSync(actualRepo, { recursive: true });
    execFileSync("git", ["init", "-b", "main"], { cwd: actualRepo });
    const real = await call("POST", "/v1/agents", { name: `Label Real ${suffix}`, plugin: "claude", cwd: actualRepo });
    writeFileSync(join(actualRepo, "named-project.txt"), "Only in named-project.txt\n");
    await open(`#/s/${real.id}`, `agent:${real.id}`);
    await ready(`document.querySelector('.convo .empty p')?.innerText === 'integration'`, "A real project named integration is preserved");
    await checkTree("integration", actualRepo, "named-project.txt");
  } finally {
    await call("POST", `${runPath}/cancel`, {});
  }
  console.log("[PASS] Real-Hub workspace labels — integration/task checkout paths, project identity and original project names");
}
