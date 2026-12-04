import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { teamLine } from "./team.ts";

const SRC_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

function walkProdSource(dir: string, acc: string[] = []): string[] {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name.startsWith(".")) continue;
    const full = join(dir, entry.name);
    const rel = relative(SRC_ROOT, full).replace(/\\/g, "/");
    if (entry.isDirectory()) {
      if (rel === "dev" || rel.startsWith("dev/")) continue;
      walkProdSource(full, acc);
      continue;
    }
    if (!/\.(ts|tsx|css)$/.test(entry.name)) continue;
    if (/\.test\.(ts|tsx)$/.test(entry.name)) continue;
    acc.push(full);
  }
  return acc;
}

const readSrc = (rel: string) => readFileSync(join(SRC_ROOT, rel), "utf8");

const COLLOQUIAL_ROUND = ["这", "一轮"].join("");

test("zero colloquial round term anywhere in apps/gui/src production source", () => {
  const hits: string[] = [];
  for (const file of walkProdSource(SRC_ROOT)) {
    const rel = relative(SRC_ROOT, file).replace(/\\/g, "/");
    const lines = readFileSync(file, "utf8").split("\n");
    lines.forEach((line, idx) => {
      if (line.includes(COLLOQUIAL_ROUND)) {
        hits.push(`${rel}:${idx + 1}: ${line.trim()}`);
      }
    });
  }
  assert.deepEqual(hits, [], `Found forbidden colloquial term (${COLLOQUIAL_ROUND}) in production source:\n${hits.join("\n")}`);
});

test("RoundSettings moves delegation explanations to hover tooltips and drops policyHint CSS", () => {
  const roundSettings = readSrc("features/session/RoundSettings.tsx");
  const sessionCss = readSrc("features/session/Session.module.css");

  assert.equal(roundSettings.includes("policyHint"), false, "RoundSettings.tsx must not render visible policyHint");
  assert.equal(roundSettings.includes("点击上方预设切换托管方式"), false);
  assert.equal(roundSettings.includes("InfoTip"), true, "RoundSettings.tsx should expose delegation explanation via InfoTip");
  assert.equal(roundSettings.includes("title: p.hint"), true, "Seg options should keep hover title tooltips");
  assert.equal(/\.policyHint\b/.test(sessionCss), false, "Session.module.css must remove unused .policyHint rule");
});

test("teamLine outputs concise member count only; concurrency note lives in hover tooltip", () => {
  assert.equal(teamLine(0), "未添加成员");
  assert.equal(teamLine(2), "2 人");
  assert.equal(teamLine(3).includes("最多同时做"), false);

  const teamTs = readSrc("lib/team.ts");
  assert.equal(teamTs.includes("最多同时做"), false, "team.ts must not concatenate visible concurrency prose");

  const teamTsx = readSrc("ui/TeamEditor.tsx");
  assert.match(teamTsx, /<span[^>]*title=\{[^}]+\}[^>]*>\s*\{teamLine\(size\)\}/, "TeamFoot should place concurrency explanation in title tooltip");
});

test("ConnectionPage LocalHubCard keeps static explanation in hover InfoTip only", () => {
  const connPage = readSrc("features/connection/ConnectionPage.tsx");

  assert.equal(
    connPage.includes("作为独立后台服务运行"),
    false,
    "ConnectionPage.tsx must not render visible static prose under LocalHubCard title",
  );
  assert.equal(
    connPage.includes("未在本机找到 crossagents 程序，可通过完整安装包或命令行安装。"),
    false,
    "ConnectionPage.tsx must not render verbose not-installed prose visibly under title",
  );
  const start = connPage.indexOf("function LocalHubCard(");
  const end = connPage.indexOf("\nfunction ", start + 1);
  assert.ok(start !== -1 && end > start, "LocalHubCard must be covered by the source guard");
  const card = connPage.slice(start, end);
  const tip = card.match(/const localHubTip =[^;]*\? "([^"]+)"\s*:\s*"([^"]+)";/);
  assert.ok(tip, "Both local hub states supply an explanation");
  for (const copy of tip.slice(1)) assert.equal(card.split(copy).length, 2, "Explanation copy must not be duplicated visibly");
  assert.match(card, /<SettingRow\s+label=\{<>[\s\S]*?<\/>\}\s+descriptionTip=\{localHubTip\}/);
  assert.equal(card.match(/\blocalHubTip\b/g)?.length, 2, "The local hub explanation belongs only to the row's description tip");
  assert.match(readSrc("ui/SettingRow.tsx"), /\{descriptionTip && <InfoTip text=\{descriptionTip\} \/>\}/);
});

test("HostGuide avoids always-visible idle explanatory paragraphs", () => {
  const hostGuide = readSrc("features/connection/HostGuide.tsx");

  assert.equal(
    hostGuide.includes('{words.detail && <div className="setting-hint">{words.detail}</div>}'),
    false,
    "HostGuide.tsx must not render idle words.detail visibly as a setting-hint paragraph",
  );
  assert.equal(
    hostGuide.includes("请先开启上一步"),
    false,
    "HostGuide.tsx must not render idle '请先开启上一步' hint visibly",
  );
});

test("NetworkPage does not duplicate InfoTip explanations with visible settings-lead prose", () => {
  const network = readSrc("views/Network.tsx");
  assert.equal(
    network.includes("settings-lead"),
    false,
    "Network.tsx must not render always-visible settings-lead explanatory paragraphs",
  );
});
