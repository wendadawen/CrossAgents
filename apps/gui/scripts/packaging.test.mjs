import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

const guiDir = new URL("..", import.meta.url);
const repoDir = new URL("../../..", import.meta.url);
const pkg = JSON.parse(readFileSync(new URL("package.json", guiDir), "utf8"));
const desktopDir = new URL("apps/desktop/", repoDir);
const mobileDir = new URL("apps/mobile/", repoDir);
const tauriConf = JSON.parse(readFileSync(new URL("src-tauri/tauri.conf.json", desktopDir), "utf8"));
const tauriBundleConf = JSON.parse(readFileSync(new URL("src-tauri/tauri.bundle.conf.json", desktopDir), "utf8"));
const webDir = new URL("apps/web/", repoDir);
const mobileConf = JSON.parse(readFileSync(new URL("src-tauri/tauri.conf.json", mobileDir), "utf8"));
const cargoToml = readFileSync(new URL("Cargo.toml", repoDir), "utf8");

test("Tauri is the sole desktop shell and Electron is removed", () => {
  assert.equal(existsSync(new URL("electron", guiDir)), false);
  assert.equal(pkg.main, undefined);
  assert.equal(pkg.build, undefined);
  for (const dep of ["electron", "electron-builder", "electron-updater"]) {
    assert.equal(pkg.dependencies?.[dep], undefined, `unexpected dependency: ${dep}`);
    assert.equal(pkg.devDependencies?.[dep], undefined, `unexpected devDependency: ${dep}`);
  }
  assert.equal(tauriConf.version, "../../gui/package.json");
  assert.equal(tauriConf.build.frontendDist, "../dist");
  assert.equal(mobileConf.build.frontendDist, "../dist");
  assert.equal(mobileConf.version, tauriConf.version);
  assert.equal(mobileConf.build.beforeDevCommand, "npm --prefix ../gui run dev -- --mode android");
  for (const icon of tauriConf.bundle.icon) {
    assert.ok(existsSync(new URL(icon, new URL("src-tauri/", desktopDir))), icon);
  }
  assert.equal(tauriBundleConf.bundle.active, true);
  assert.deepEqual(tauriBundleConf.bundle.targets, ["nsis", "app", "dmg"]);
  assert.deepEqual(tauriBundleConf.bundle.externalBin, ["binaries/crossagents", "binaries/crossagents-link"]);
});

test("GUI and Cargo workspace versions stay aligned", () => {
  const cargoVersion = /\[workspace\.package\][^[]*?\nversion\s*=\s*"([^"]+)"/.exec(cargoToml)?.[1];
  assert.ok(cargoVersion, "missing [workspace.package].version in Cargo.toml");
  assert.equal(pkg.version, cargoVersion);
});

test("real browser UI tests run outside the parallel unit test pool", () => {
  const src = new URL("src/", guiDir);
  for (const name of readdirSync(src, { recursive: true })) {
    if (!name.endsWith(".test.ts")) continue;
    assert.doesNotMatch(readFileSync(new URL(name.replaceAll("\\", "/"), src), "utf8"), /cdp-browser\.mjs/, name);
  }
  assert.match(pkg.scripts["test:browser-ui"], /--test-concurrency=1\b/);
  const ci = readFileSync(new URL(".github/workflows/ci.yml", repoDir), "utf8");
  assert.match(ci, /npm --prefix apps\/gui test\n[\s\S]*?npm --prefix apps\/gui run test:browser-ui/);
});

test("manual desktop route allowlist and startup coupling are physically removed", () => {
  assert.equal(existsSync(new URL("shared/hub-routes.json", guiDir)), false);
  assert.equal(existsSync(new URL("src-tauri/src/routes.rs", desktopDir)), false);
  assert.equal(existsSync(new URL("src-tauri/src/startup.rs", desktopDir)), false);
});

test("each platform builds the shared GUI from its own npm entry", () => {
  for (const [dir, entry, mode, app] of [
    [desktopDir, "build:frontend", "tauri", "desktop"],
    [mobileDir, "build", "android", "mobile"],
    [webDir, "build", "pwa", "web"],
  ]) {
    const host = JSON.parse(readFileSync(new URL("package.json", dir), "utf8"));
    assert.ok(host.scripts[entry].startsWith(
      `npm --prefix ../gui run build -- --mode ${mode} --outDir ../${app}/dist --emptyOutDir`,
    ), app);
  }
});
