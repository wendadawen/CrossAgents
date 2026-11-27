#!/usr/bin/env node
// 同步校验并自增 CrossAgents 全仓库版本号：
// - Cargo.toml ([workspace.package].version)
// - Cargo.lock (全部本地 workspace crossagents-* crate)
// - apps/gui/package.json (.version)
// - apps/gui/package-lock.json (.version 与 packages[""].version)
//
// 用法：
//   node scripts/bump-version.mjs --check          # 仅校验四个文件版本号是否一致
//   node scripts/bump-version.mjs [--stage]        # 补丁位 +1（如 0.3.17 -> 0.3.18）
//   node scripts/bump-version.mjs 0.4.0 [--stage]  # 指定目标版本号

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const VERSION_FILES = [
  "Cargo.toml",
  "Cargo.lock",
  "apps/gui/package.json",
  "apps/gui/package-lock.json",
];

const CARGO_TOML_PATH = new URL("../Cargo.toml", import.meta.url);
const CARGO_LOCK_PATH = new URL("../Cargo.lock", import.meta.url);
const GUI_PKG_PATH = new URL("../apps/gui/package.json", import.meta.url);
const GUI_LOCK_PATH = new URL("../apps/gui/package-lock.json", import.meta.url);

const args = process.argv.slice(2);
const checkOnly = args.includes("--check");
const stage = args.includes("--stage");
const wanted = args.find((arg) => !arg.startsWith("-"));

function fail(message) {
  console.error(`bump-version: ${message}`);
  process.exit(1);
}

function readCargoVersion(cargoToml) {
  const match = /\[workspace\.package\][^[]*?\r?\nversion\s*=\s*"([^"]+)"/.exec(cargoToml);
  if (!match) fail("Cargo.toml 中找不到 [workspace.package].version");
  return match[1];
}

function readWorkspaceLockVersions(cargoLock) {
  const blocks = cargoLock.split(/(?=^\[\[package\]\])/m);
  const versions = [];
  for (const block of blocks) {
    const name = /^name\s*=\s*"(crossagents-[^"]+)"/m.exec(block)?.[1];
    if (!name || /^source\s*=/m.test(block)) continue;
    const version = /^version\s*=\s*"([^"]+)"/m.exec(block)?.[1];
    if (!version) fail(`Cargo.lock 中 ${name} 缺少 version 字段`);
    versions.push({ name, version });
  }
  if (versions.length === 0) fail("Cargo.lock 中找不到任何本地 crossagents-* crate");
  return versions;
}

function inspectAll() {
  const cargoToml = readFileSync(CARGO_TOML_PATH, "utf8");
  const cargoLock = readFileSync(CARGO_LOCK_PATH, "utf8");
  const guiPkgText = readFileSync(GUI_PKG_PATH, "utf8");
  const guiLockText = readFileSync(GUI_LOCK_PATH, "utf8");

  const cargoVersion = readCargoVersion(cargoToml);
  const lockCrates = readWorkspaceLockVersions(cargoLock);
  const guiPkg = JSON.parse(guiPkgText);
  const guiLock = JSON.parse(guiLockText);

  const mismatches = [];
  for (const crate of lockCrates) {
    if (crate.version !== cargoVersion) {
      mismatches.push(`Cargo.lock(${crate.name})=${crate.version}`);
    }
  }
  if (guiPkg.version !== cargoVersion) {
    mismatches.push(`apps/gui/package.json=${guiPkg.version}`);
  }
  if (guiLock.version !== cargoVersion) {
    mismatches.push(`apps/gui/package-lock.json(root)=${guiLock.version}`);
  }
  if (guiLock.packages?.[""]?.version !== cargoVersion) {
    mismatches.push(`apps/gui/package-lock.json(packages[""])=${guiLock.packages?.[""]?.version}`);
  }

  return {
    cargoVersion,
    crateCount: lockCrates.length,
    mismatches,
    cargoToml,
    cargoLock,
    guiPkgText,
    guiLockText,
  };
}

function bumpPatch(version) {
  if (!/^\d+\.\d+\.\d+$/.test(version)) fail(`版本号格式不支持自动自增: ${version}`);
  const [major, minor, patch] = version.split(".").map(Number);
  return `${major}.${minor}.${patch + 1}`;
}

function updateCargoToml(text, from, to) {
  let replaced = false;
  const next = text.replace(
    /(\[workspace\.package\][^[]*?\r?\nversion\s*=\s*")[^"]+(")/,
    (_, prefix, suffix) => {
      replaced = true;
      return `${prefix}${to}${suffix}`;
    },
  );
  if (!replaced || readCargoVersion(next) !== to) {
    fail(`更新 Cargo.toml 版本号失败 (${from} -> ${to})`);
  }
  return next;
}

function updateCargoLock(text, to) {
  let count = 0;
  const blocks = text.split(/(?=^\[\[package\]\])/m);
  const next = blocks
    .map((block) => {
      if (!/^name\s*=\s*"crossagents-[^"]+"/m.test(block) || /^source\s*=/m.test(block)) {
        return block;
      }
      count += 1;
      return block.replace(/^(version\s*=\s*")[^"]+(")/m, `$1${to}$2`);
    })
    .join("");
  if (count === 0) fail("Cargo.lock 中没有更新到任何 workspace crate");
  return next;
}

function updateGuiPackageJson(text, from, to) {
  const needle = `"version": "${from}"`;
  if (!text.includes(needle)) {
    fail(`apps/gui/package.json 中找不到 ${needle}`);
  }
  const next = text.replace(needle, `"version": "${to}"`);
  if (JSON.parse(next).version !== to) {
    fail("更新 apps/gui/package.json 后校验失败");
  }
  return next;
}

function updateGuiPackageLock(text, from, to) {
  const before = JSON.parse(text);
  let remaining = 2;
  const next = text.replaceAll(`"version": "${from}"`, (hit) =>
    remaining-- > 0 ? `"version": "${to}"` : hit,
  );
  if (remaining !== 0) {
    fail(`apps/gui/package-lock.json 仅匹配到 ${2 - remaining}/2 处 "version": "${from}"`);
  }
  const after = JSON.parse(next);
  const aligned = after.version === to && after.packages?.[""]?.version === to;
  after.version = from;
  after.packages[""].version = from;
  if (!aligned || JSON.stringify(after) !== JSON.stringify(before)) {
    fail("更新 apps/gui/package-lock.json 时发生非预期改动");
  }
  return next;
}

const state = inspectAll();
if (state.mismatches.length > 0) {
  fail(`版本号不一致 (Cargo.toml=${state.cargoVersion}): ${state.mismatches.join(", ")}`);
}

if (checkOnly) {
  console.log(
    `version check ok: ${state.cargoVersion} (Cargo.toml + ${state.crateCount} Cargo.lock crates + apps/gui/package.json + apps/gui/package-lock.json)`,
  );
  process.exit(0);
}

const nextVersion = wanted ?? bumpPatch(state.cargoVersion);
if (!/^\d+\.\d+\.\d+$/.test(nextVersion)) {
  fail(`无效的目标版本号: ${nextVersion}`);
}
if (nextVersion === state.cargoVersion) {
  fail(`目标版本号与当前一致: ${nextVersion}`);
}

const nextCargoToml = updateCargoToml(state.cargoToml, state.cargoVersion, nextVersion);
const nextCargoLock = updateCargoLock(state.cargoLock, nextVersion);
const nextGuiPkg = updateGuiPackageJson(state.guiPkgText, state.cargoVersion, nextVersion);
const nextGuiLock = updateGuiPackageLock(state.guiLockText, state.cargoVersion, nextVersion);

writeFileSync(CARGO_TOML_PATH, nextCargoToml);
writeFileSync(CARGO_LOCK_PATH, nextCargoLock);
writeFileSync(GUI_PKG_PATH, nextGuiPkg);
writeFileSync(GUI_LOCK_PATH, nextGuiLock);

if (stage) {
  execFileSync("git", ["add", ...VERSION_FILES], { cwd: ROOT, stdio: "inherit" });
}

console.log(`bumped version: ${state.cargoVersion} -> ${nextVersion} (${state.crateCount} workspace crates)`);
