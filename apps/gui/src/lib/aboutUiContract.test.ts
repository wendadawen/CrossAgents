import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path: string) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

test("About uses shared aligned setting rows for version values and compact update status", () => {
  const about = read("views/settings/AboutPage.tsx");
  const row = read("ui/SettingRow.tsx");
  const css = read("ui/SettingRow.module.css");
  assert.match(about, /<SettingRow label="界面">\s*<span className="mono">/);
  assert.match(about, /<SettingRow label="Hub">/);
  assert.match(about, /status === "connected" && hub/);
  assert.match(about, /status === "connecting" \? "连接中…" : "未连接"/);
  assert.doesNotMatch(about, /hub\.home|label="界面" hint=|className="setting-hint">\{installError/);
  assert.match(about, /<SettingRow\s+label=\{failure/);
  assert.match(about, /<span role="status">\{text\}<\/span>/);
  assert.match(row, /className=\{styles\.rowBody\}/);
  assert.match(row, /className=\{styles\.rowControl\}/);
  assert.match(css, /\.row\s*\{[^}]*align-items:\s*center;[^}]*justify-content:\s*space-between;[^}]*min-width:\s*0;/s);
  assert.match(css, /\.rowBody\s*\{[^}]*min-width:\s*0;[^}]*flex:\s*1 1 auto;/s);
  assert.match(css, /\.rowControl\s*\{[^}]*align-items:\s*center;[^}]*flex-shrink:\s*0;/s);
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
