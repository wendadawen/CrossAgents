import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const desktop = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const gui = resolve(desktop, "../gui");
const repo = resolve(desktop, "../..");
const windows = process.platform === "win32";
if (!windows && process.platform !== "darwin") throw new Error("Tauri desktop bundles are built on Windows or macOS");

const host = execFileSync("rustc", ["-vV"], { cwd: repo, encoding: "utf8" })
  .split(/\r?\n/).find((line) => line.startsWith("host: "))?.slice(6);
if (!host) throw new Error("Could not determine the Rust host target");
const version = JSON.parse(readFileSync(join(gui, "package.json"), "utf8")).version;
const run = (program, args, cwd = desktop) => execFileSync(program, args, { cwd, stdio: "inherit" });
const npm = (args) => run(process.execPath, [process.env.npm_execpath, ...args]);
const tauri = (args) => run(process.execPath, [join(gui, "node_modules/@tauri-apps/cli/tauri.js"), ...args]);
// The machine the bundle is for: this one, or another (CROSSAGENTS_BUNDLE_TARGET, e.g. an
// Apple silicon bundle built on an Intel Mac). A bundle for another machine cannot run its
// binaries here, so their version is read from the file instead.
const target = process.env.CROSSAGENTS_BUNDLE_TARGET || host;
const cross = target !== host;
const targetArgs = cross ? ["--target", target] : [];

run("cargo", ["build", "--release", "--locked", ...targetArgs, "-p", "crossagents-cli", "-p", "crossagents-link"], repo);
const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
  cwd: repo, encoding: "utf8",
}));
const suffix = windows ? ".exe" : "";
const binaries = join(desktop, "src-tauri", "binaries");
mkdirSync(binaries, { recursive: true });
for (const name of ["crossagents", "crossagents-link"]) {
  const source = cross
    ? join(metadata.target_directory, target, "release", name + suffix)
    : join(metadata.target_directory, "release", name + suffix);
  if (cross) {
    if (!readFileSync(source).includes(Buffer.from(version))) throw new Error(`${name} does not carry GUI version ${version}`);
  } else {
    const output = execFileSync(source, ["--version"], { encoding: "utf8" }).trim();
    if (output.split(/\s+/).at(-1) !== version) throw new Error(`${name} version does not match GUI ${version}: ${output}`);
  }
  copyFileSync(source, join(binaries, `${name}-${target}${suffix}`));
}

npm(["run", "build:frontend"]);
const configs = ["--config", "src-tauri/tauri.bundle.conf.json"];
const updateEndpoint = process.env.CROSSAGENTS_TAURI_UPDATE_ENDPOINT;
const updatePubkey = process.env.CROSSAGENTS_TAURI_UPDATE_PUBKEY;
if (updateEndpoint || updatePubkey) {
  const endpoint = updateEndpoint && new URL(updateEndpoint);
  if (!endpoint || endpoint.protocol !== "https:" || !updatePubkey || !process.env.TAURI_SIGNING_PRIVATE_KEY) {
    throw new Error("Signed builds require an HTTPS update endpoint, public key and Tauri signing private key");
  }
  configs.push("--config", JSON.stringify({
    bundle: { createUpdaterArtifacts: true },
    plugins: { updater: { endpoints: [endpoint.href], pubkey: updatePubkey.trim(), requireSignedVersion: true } },
  }));
}
if (!windows) {
  tauri(["icon", "../gui/build/icon.png", "--output", "src-tauri/binaries/icons"]);
  configs.push("--config", JSON.stringify({
    bundle: {
      icon: ["binaries/icons/icon.icns", "../../gui/build/icon.png"],
      ...(process.env.APPLE_SIGNING_IDENTITY ? {} : { macOS: { signingIdentity: "-", hardenedRuntime: false } }),
    },
  }));
}
tauri(["build", ...configs, ...targetArgs,
  "--features", "bundled-hub", "--bundles", windows ? "nsis" : "app,dmg", "--", "--locked"]);
