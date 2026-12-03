import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const source = readFileSync(new URL("./AboutPage.tsx", import.meta.url), "utf8");

function stateCase(state: string): string {
  const cases = source.split(/\bcase /);
  const branch = cases.find((entry) => entry.startsWith(`"${state}":`));
  assert.ok(branch, `Missing update state ${state}`);
  return branch.split("\n  }")[0];
}

test("update states display concise, distinct real states and retain their actions", () => {
  assert.match(stateCase("manual"), /不支持自动更新/);
  assert.match(stateCase("idle"), /尚未检查.*action = check/);
  assert.match(stateCase("checking"), /正在检查/);
  assert.match(stateCase("latest"), /text = "已是最新版本"; action = check/);
  assert.match(stateCase("available"), /state\.version/);
  assert.match(stateCase("available"), /立即更新.*bridge\?\.download.*triggerInstall/);
  assert.match(stateCase("downloading"), /state\.version.*state\.percent/);
  assert.match(stateCase("installing"), /state\.version/);
  assert.match(stateCase("ready"), /state\.permission_needed/);
  assert.match(stateCase("ready"), /去开启权限.*立即安装/);
  assert.match(stateCase("ready"), /state\.restart_in/);
  assert.match(stateCase("ready"), /autoInstall/);
  assert.match(stateCase("ready"), /重启并安装/);
  assert.match(stateCase("error"), /更新失败.*state\.message.*重试/);
  assert.doesNotMatch(source, /checked_at|toLocaleString|updateHint/);
});

test("failed updates and installation errors retain the full diagnostic in an expandable control", () => {
  assert.match(source, /const failure = installError \|\|/);
  assert.match(source, /<OneLine tone="danger" title=\{[^}]+\}[^\n]*>\{failure\}<\/OneLine>/);
  assert.match(source, /setInstallError\(err instanceof Error \? err\.message : String\(err\)\)/);
  assert.match(source, /<OneLine tone="danger" title="保存失败"[^\n]*>\{mirrorError\}<\/OneLine>/);
});
