#!/usr/bin/env node
// 同步校验并自增 CrossAgents 全仓库版本号：
// - Cargo.toml ([workspace.package].version)
// - Cargo.lock (全部本地 workspace crossagents-* crate)
// - apps/gui/package.json 与 apps/gui/package-lock.json
//
// 用法：
//   node scripts/bump-version.mjs --check          # 仅校验四个文件版本号是否一致
//   node scripts/bump-version.mjs [--stage]        # 补丁位 +1（如 0.3.19 -> 0.3.20）
//   node scripts/bump-version.mjs 0.4.0 [--stage]  # 指定目标版本号

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const CARGO_TOML_PATH = new URL("../Cargo.toml", import.meta.url);
const CARGO_LOCK_PATH = new URL("../Cargo.lock", import.meta.url);
const NESTED_CARGO_LOCKS = [
  {
    rel: "apps/android/wasm/Cargo.lock",
    url: new URL("../apps/android/wasm/Cargo.lock", import.meta.url),
    crates: ["crossagents-link"],
  },
];

const NODE_PACKAGES = [
  {
    pkgRel: "apps/gui/package.json",
    lockRel: "apps/gui/package-lock.json",
    pkgUrl: new URL("../apps/gui/package.json", import.meta.url),
    lockUrl: new URL("../apps/gui/package-lock.json", import.meta.url),
  },
];

const VERSION_FILES = [
  "Cargo.toml",
  "Cargo.lock",
  ...NESTED_CARGO_LOCKS.map((entry) => entry.rel),
  ...NODE_PACKAGES.flatMap((entry) => [entry.pkgRel, entry.lockRel]),
];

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
  const cargoVersion = readCargoVersion(cargoToml);
  const lockCrates = readWorkspaceLockVersions(cargoLock);

  const mismatches = [];
  for (const crate of lockCrates) {
    if (crate.version !== cargoVersion) {
      mismatches.push(`Cargo.lock(${crate.name})=${crate.version}`);
    }
  }

  const nestedLocks = NESTED_CARGO_LOCKS.map((entry) => {
    const text = readFileSync(entry.url, "utf8");
    const found = readWorkspaceLockVersions(text).filter((c) => entry.crates.includes(c.name));
    if (found.length !== entry.crates.length) {
      fail(`${entry.rel} 缺少预期的本地 crate (${entry.crates.join(", ")})`);
    }
    for (const crate of found) {
      if (crate.version !== cargoVersion) {
        mismatches.push(`${entry.rel}(${crate.name})=${crate.version}`);
      }
    }
    return { ...entry, text };
  });

  const nodeStates = NODE_PACKAGES.map((entry) => {
    const pkgText = readFileSync(entry.pkgUrl, "utf8");
    const lockText = readFileSync(entry.lockUrl, "utf8");
    const pkg = JSON.parse(pkgText);
    const lock = JSON.parse(lockText);
    if (pkg.version !== cargoVersion) {
      mismatches.push(`${entry.pkgRel}=${pkg.version}`);
    }
    if (lock.version !== cargoVersion) {
      mismatches.push(`${entry.lockRel}(root)=${lock.version}`);
    }
    if (lock.packages?.[""]?.version !== cargoVersion) {
      mismatches.push(`${entry.lockRel}(packages[""])=${lock.packages?.[""]?.version}`);
    }
    return { ...entry, pkgText, lockText };
  });

  return {
    cargoVersion,
    crateCount: lockCrates.length,
    mismatches,
    cargoToml,
    cargoLock,
    nestedLocks,
    nodeStates,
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

function updateCargoLock(text, to, onlyCrates = null) {
  let count = 0;
  const blocks = text.split(/(?=^\[\[package\]\])/m);
  const next = blocks
    .map((block) => {
      const name = /^name\s*=\s*"(crossagents-[^"]+)"/m.exec(block)?.[1];
      if (!name || /^source\s*=/m.test(block)) {
        return block;
      }
      if (onlyCrates && !onlyCrates.includes(name)) {
        return block;
      }
      count += 1;
      return block.replace(/^(version\s*=\s*")[^"]+(")/m, `$1${to}$2`);
    })
    .join("");
  if (count === 0) fail("Cargo.lock 中没有更新到任何 workspace crate");
  return next;
}

function updatePackageJson(text, rel, from, to) {
  const needle = `"version": "${from}"`;
  if (!text.includes(needle)) {
    fail(`${rel} 中找不到 ${needle}`);
  }
  const next = text.replace(needle, `"version": "${to}"`);
  if (JSON.parse(next).version !== to) {
    fail(`更新 ${rel} 后校验失败`);
  }
  return next;
}

function updatePackageLock(text, rel, from, to) {
  const before = JSON.parse(text);
  let replaced = 0;
  const next = text.replaceAll(`"version": "${from}"`, (hit) => {
    if (replaced < 2) {
      replaced += 1;
      return `"version": "${to}"`;
    }
    return hit;
  });
  if (replaced !== 2) {
    fail(`${rel} 仅匹配到 ${replaced}/2 处 "version": "${from}"`);
  }
  const after = JSON.parse(next);
  const aligned = after.version === to && after.packages?.[""]?.version === to;
  after.version = from;
  after.packages[""].version = from;
  if (!aligned || JSON.stringify(after) !== JSON.stringify(before)) {
    fail(`更新 ${rel} 时发生非预期改动`);
  }
  return next;
}

const state = inspectAll();
if (state.mismatches.length > 0) {
  fail(`版本号不一致 (Cargo.toml=${state.cargoVersion}): ${state.mismatches.join(", ")}`);
}

if (checkOnly) {
  console.log(
    `version check ok: ${state.cargoVersion} (Cargo.toml + ${state.crateCount} Cargo.lock crates + apps/gui)`,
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
const nextNestedLocks = state.nestedLocks.map((entry) => ({
  ...entry,
  nextText: updateCargoLock(entry.text, nextVersion, entry.crates),
}));
const nextNodes = state.nodeStates.map((node) => ({
  ...node,
  nextPkg: updatePackageJson(node.pkgText, node.pkgRel, state.cargoVersion, nextVersion),
  nextLock: updatePackageLock(node.lockText, node.lockRel, state.cargoVersion, nextVersion),
}));

writeFileSync(CARGO_TOML_PATH, nextCargoToml);
writeFileSync(CARGO_LOCK_PATH, nextCargoLock);
for (const entry of nextNestedLocks) {
  writeFileSync(entry.url, entry.nextText);
}
for (const node of nextNodes) {
  writeFileSync(node.pkgUrl, node.nextPkg);
  writeFileSync(node.lockUrl, node.nextLock);
}

if (stage) {
  execFileSync("git", ["add", ...VERSION_FILES], { cwd: ROOT, stdio: "inherit" });
}

console.log(`bumped version: ${state.cargoVersion} -> ${nextVersion} (${state.crateCount} workspace crates + gui)`);
