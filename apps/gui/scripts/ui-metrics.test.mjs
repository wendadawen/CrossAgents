// UI metrics guard: numbers may only go down (ratchet), the new directories stay at 0,
// and the 720 / 1180 breakpoints agree everywhere (tokens.css, frame.css, platform/breakpoints.ts).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  checkBreakpoints,
  importsDataLayer,
  isDataLayerExempt,
  isPageFile,
  isPlatformExempt,
  measure,
  NEW_DIRS,
  platformChecksIn,
} from "./ui-metrics.mjs";

const limits = JSON.parse(readFileSync(fileURLToPath(new URL("./ui-metrics.json", import.meta.url)), "utf8"));
const current = measure();

function ratchet(label, now, limit) {
  assert.ok(now <= limit, `${label} is ${now}, over the limit ${limit} in scripts/ui-metrics.json`);
  assert.ok(now >= limit, `${label} dropped to ${now} (limit ${limit}): lower it in scripts/ui-metrics.json in this same change`);
}

test("every UI metric is at its recorded limit (down only)", () => {
  const keys = new Set([...Object.keys(current.total), ...Object.keys(limits.total)]);
  for (const key of keys) {
    assert.ok(key in limits.total, `ui-metrics.json has no limit for ${key}`);
    assert.ok(key in current.total, `ui-metrics.json has a limit for unknown metric ${key}`);
    ratchet(key, current.total[key], limits.total[key]);
  }
});

test("new directories stay at 0", () => {
  for (const dir of NEW_DIRS) {
    for (const [key, now] of Object.entries(current.newDirs[dir])) {
      ratchet(`${dir}/ ${key}`, now, limits.newDirs?.[dir]?.[key] ?? 0);
    }
  }
});

test("breakpoints 720 and 1180 agree: breakpoints.ts = tokens.css, frame.css, components", () => {
  assert.deepEqual(checkBreakpoints(), []);
});

test("globalCssSelectors stays within optional max ceiling", () => {
  assert.equal(typeof current.globalCssSelectors, "number");
  const ceiling = limits.max?.globalCssSelectors;
  if (typeof ceiling === "number") {
    assert.ok(
      current.globalCssSelectors <= ceiling,
      `globalCssSelectors is ${current.globalCssSelectors}, over max.globalCssSelectors ${ceiling} in scripts/ui-metrics.json`,
    );
  }
});

test("checkBreakpoints catches stray widths and a mismatch with tokens.css", async () => {
  const { mkdtempSync, mkdirSync, writeFileSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const src = mkdtempSync(join(tmpdir(), "ui-metrics-"));
  for (const d of ["styles", "platform", "ui"]) mkdirSync(join(src, d));
  writeFileSync(join(src, "platform/breakpoints.ts"), "export const BP_NARROW = 720;\nexport const BP_OVERLAY_PANEL = 1180;\n");
  writeFileSync(join(src, "styles/tokens.css"), ":root { --bp-narrow: 760px; --bp-overlay-panel: 1180px; }");
  writeFileSync(join(src, "styles/frame.css"), "@container app (max-width: 1179px) {} @container app (max-width: 900px) {}");
  writeFileSync(join(src, "ui/A.module.css"), "@container app (max-width: 1179px) {} @media (max-width: 719px) {}");
  const problems = checkBreakpoints(src);
  assert.equal(problems.length, 4, problems.join("\n"));
  assert.deepEqual(checkBreakpoints(mkdtempSync(join(tmpdir(), "ui-metrics-"))), []);
});

test("importsDataLayer resolves relative paths against rel", () => {
  assert.equal(importsDataLayer('import { x } from "../state/hub";', "views/Foo.tsx"), true);
  assert.equal(importsDataLayer('import { x } from "../../state/outbox";', "features/home/Bar.ts"), true);
  assert.equal(importsDataLayer('import { x } from "../../state/agents";', "features/home/Bar.ts"), true);
  assert.equal(importsDataLayer('import { x } from "../../state/runTree";', "features/home/Bar.ts"), true);
  assert.equal(importsDataLayer('import { x } from "../../state/terminals";', "features/home/Bar.ts"), true);
  assert.equal(importsDataLayer('import { x } from "../../state/servicesActions";', "features/home/Bar.ts"), true);
  assert.equal(importsDataLayer('import { x } from "../../state/hubInstallJobs";', "features/home/Bar.ts"), true);
  assert.equal(importsDataLayer('import { x } from "../../state/humanItems";', "features/home/Bar.ts"), true);
  assert.equal(importsDataLayer('import { x } from "../../state/notices";', "features/home/Bar.ts"), true);
  assert.equal(importsDataLayer('import { x } from "../../state/hubCacheStore";', "features/home/Bar.ts"), true);
  assert.equal(importsDataLayer('import { x } from "./api";', "App.tsx"), true);
  assert.equal(importsDataLayer('import { x } from "./api";', "views/Foo.tsx"), false);
  assert.equal(importsDataLayer('import { x } from "../lib/api";', "views/Foo.tsx"), false);
  assert.equal(importsDataLayer('import { x } from "../state/panes";', "views/Foo.tsx"), false);
});

test("isPageFile uses explicit rel allowlist instead of basename suffix", () => {
  assert.equal(isPageFile("features/home/HomePage.tsx"), true);
  assert.equal(isPageFile("app/AppMainRoute.tsx"), true);
  assert.equal(isPageFile("features/home/NewFakePage.tsx"), false);
  assert.equal(isPageFile("views/SomePage.tsx"), false);
});

test("isPlatformExempt and platformChecksIn catch new primitives and exempt platform/remote/dev/api", () => {
  assert.equal(isPlatformExempt("platform/capabilities.ts"), true);
  assert.equal(isPlatformExempt("remote/client.ts"), true);
  assert.equal(isPlatformExempt("dev/MockBridge.ts"), true);
  assert.equal(isPlatformExempt("api.ts"), true);
  assert.equal(isPlatformExempt("main.tsx"), true);
  assert.equal(isPlatformExempt("lib/hub.ts"), false);
  assert.equal(isPlatformExempt("features/hosts/model.ts"), false);
  assert.equal(isPlatformExempt("app/BannersPage.tsx"), false);

  const sample = `
    window.crossagents?.foo();
    const t = window.__TAURI_INTERNALS__ || window.__TAURI__;
    const ua = navigator.userAgent + navigator.maxTouchPoints;
    const ok = getPlatform();
  `;
  assert.equal(platformChecksIn(sample), 5);
  assert.equal(isDataLayerExempt("main.tsx"), true);
});

test("measure counts .ts data imports and api calls but exempts use* hooks", async () => {
  const { mkdtempSync, mkdirSync, writeFileSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const src = mkdtempSync(join(tmpdir(), "ui-metrics-code-"));
  for (const d of ["features/demo", "views"]) mkdirSync(join(src, d), { recursive: true });
  writeFileSync(
    join(src, "features/demo/helper.ts"),
    'import { x } from "../../api";\nimport { h } from "../../state/hub";\nexport const f = () => api.ping() + api?.pong() + x + h;\n',
  );
  writeFileSync(
    join(src, "features/demo/useDemoData.ts"),
    'import { x } from "../../api";\nexport const useDemoData = () => api.ping() + x;\n',
  );
  writeFileSync(
    join(src, "views/UnlistedPage.tsx"),
    'import { y } from "../state/session";\nexport const UnlistedPage = () => api.list() + y;\n',
  );
  const res = measure(src);
  assert.equal(res.newDirs.features.dataImportComponents, 1);
  assert.equal(res.newDirs.features.apiCallsOutsidePages, 2);
  assert.equal(res.total.dataImportComponents, 1);
  assert.equal(res.total.apiCallsOutsidePages, 1);
});
