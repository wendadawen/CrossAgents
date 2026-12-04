import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path: string) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

test("About uses shared aligned setting rows for version values and compact update status", () => {
  const about = read("views/settings/AboutPage.tsx");
  const row = read("ui/SettingRow.tsx");
  const css = read("ui/SettingRow.module.css");
  assert.match(about, /label="界面"\s+value=\{\{ kind: "mono", text: buildTag\(page\)/);
  assert.match(about, /label="Hub"\s+value=/);
  assert.match(about, /status === "connected" && hub/);
  assert.match(about, /status === "connecting" \? "连接中…" : "未连接"/);
  assert.doesNotMatch(about, /hub\.home|setting-line|monoHint/);
  assert.match(about, /label="更新"\s+value=/);
  assert.match(about, /<span role="status">\{text\}<\/span>/);
  assert.match(row, /descriptionTip\?: string/);
  assert.match(row, /value\?: SettingValue/);
  assert.match(row, /control\?: ReactNode/);
  assert.doesNotMatch(row, /children\??:|monoHint|setting-line/);
  assert.match(css, /\.row\s*\{[^}]*flex-wrap:\s*wrap;/s);
  assert.match(css, /\.rowControl\s*\{[^}]*flex-wrap:\s*wrap;[^}]*min-width:\s*0;[^}]*max-width:\s*100%;/s);
  assert.match(css, /\.rowValue\s*\{[^}]*overflow-wrap:\s*anywhere;/s);
  assert.doesNotMatch(css, /text-overflow:\s*ellipsis|white-space:\s*nowrap/);
});

test("self-check rows expose only a compact status by default and can expand diagnostics", () => {
  for (const file of ["views/services/ServiceAccountCard.tsx", "views/services/VendorCliSection.tsx"]) {
    const page = read(file);
    assert.match(page, /presentSelfCheck\(/);
    assert.match(page, /<OneLine[^\n]*title=\{[^}]+\}>\{(?:check\.)?detail\}<\/OneLine>/);
  }
  const line = read("ui/RunWidgets.module.css");
  assert.match(line, /\.onelineTitle\s*\{[^}]*white-space:\s*nowrap;/s);
  assert.match(line, /\.onelineBody\s*\{[^}]*overflow:\s*auto;[^}]*white-space:\s*pre-wrap;[^}]*overflow-wrap:\s*anywhere;/s);
});
