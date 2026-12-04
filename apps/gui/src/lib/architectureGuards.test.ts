import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { catalogEvent } from "./catalogEvents.ts";

const srcDir = fileURLToPath(new URL("..", import.meta.url));
const repoRoot = join(srcDir, "../../..");

function readRepo(rel: string): string {
  return readFileSync(join(repoRoot, rel), "utf8");
}

function readGui(rel: string): string {
  return readFileSync(join(srcDir, rel), "utf8");
}

function walkRsFiles(relDir: string): string[] {
  const out: string[] = [];
  const visit = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) visit(full);
      else if (entry.name.endsWith(".rs")) out.push(full);
    }
  };
  visit(join(repoRoot, relDir));
  return out;
}

test("Guard 1: claude_native has zero sibling-driver dependencies and uses DialectCaps + StreamJsonHooks", () => {
  const claudeFiles = walkRsFiles("crates/drivers/src/claude_native");
  assert.ok(claudeFiles.length >= 2);
  for (const file of claudeFiles) {
    const src = readFileSync(file, "utf8");
    assert.equal(src.includes("codebuddy_native"), false, `${file} must not reference codebuddy_native`);
  }

  const dialectRs = readRepo("crates/drivers/src/claude_native/dialect.rs");
  assert.equal(/pub(?:\(crate\))?\s+struct\s+DialectCaps/.test(dialectRs), true);
  assert.equal(/pub(?:\(crate\))?\s+trait\s+StreamJsonHooks/.test(dialectRs), true);

  for (const sibling of [
    "crates/drivers/src/codebuddy_native/mod.rs",
  ]) {
    const src = readRepo(sibling);
    assert.equal(src.includes("ClaudeNativeDriver::with_dialect"), true, sibling);
    assert.equal(/impl\s+StreamJsonHooks\s+for\s+/.test(src), true, sibling);
  }
});

test("Guard 2: unified egress control plane handles HTTP + SOCKS5, runtime-host gateway, MCP bypass, link direct & no credential leaks", () => {
  const bridge = readRepo("crates/drivers/src/socks5_bridge.rs");
  for (const sym of [
    "rewrite_proxy_env",
    "resolve_cli_proxy",
    "socks5_connect",
    "proxy_auth_header",
    "HTTP/1.1 501 Not Implemented",
  ]) {
    assert.equal(bridge.includes(sym), true, `socks5_bridge missing ${sym}`);
  }

  const hostServe = readRepo("crates/drivers/src/host/serve.rs");
  assert.equal(hostServe.includes("crate::socks5_bridge::rewrite_proxy_env"), true);

  const mcpCmd = readRepo("crates/cli/src/cmd/mcp.rs");
  assert.equal(mcpCmd.includes(".no_proxy()"), true);

  const hubLink = readRepo("crates/hub/src/transport/link.rs");
  assert.equal(hubLink.includes('eq_ignore_ascii_case("direct")'), true);
  assert.equal(hubLink.includes("socks5_bridge::resolve_cli_proxy"), true);
  assert.equal(hubLink.includes("reload_for_network"), true);

  const linkRuntime = walkRsFiles("crates/link/src/runtime")
    .map((file) => readFileSync(file, "utf8"))
    .join("\n");
  assert.equal(linkRuntime.includes('eq_ignore_ascii_case("direct")'), true);
  assert.equal(linkRuntime.includes("redact_proxy_in_err"), true);

  const hubInstall = readRepo("crates/hub/src/plugins/install.rs");
  assert.equal(hubInstall.includes("run_with_proxy"), true);

  const webPush = readRepo("crates/hub/src/transport/web_push.rs");
  assert.equal(webPush.includes("http_client_for_proxy_async"), true);

  const processModRs = readRepo("crates/drivers/src/process/mod.rs");
  assert.equal(processModRs.includes("apply_cli_path"), true);
  assert.equal(processModRs.includes("apply_cli_path_with_env"), true);
  assert.equal(processModRs.includes("ensure_cli_path_in_env"), true);
  assert.equal(processModRs.includes("socks5_connect"), true);

  const processEnvRs = readRepo("crates/drivers/src/process/env.rs");
  assert.equal(/pub(?:\(crate\))?\s+fn\s+apply_cli_path\(/.test(processEnvRs), true);
  assert.equal(/pub(?:\(crate\))?\s+fn\s+apply_cli_path_with_env\(/.test(processEnvRs), true);
  assert.equal(/pub(?:\(crate\))?\s+fn\s+ensure_cli_path_in_env\(/.test(processEnvRs), true);

  const netProbeRs = readRepo("crates/drivers/src/process/net_probe.rs");
  assert.equal(netProbeRs.includes("socks5_connect"), true);
  assert.equal(netProbeRs.includes("proxy_auth_header"), true);
  assert.equal(readRepo("crates/drivers/src/launch.rs").includes("ensure_cli_path_in_env"), true);
  assert.equal(readRepo("crates/drivers/src/host/serve.rs").includes("ensure_cli_path_in_env"), true);
  assert.equal(readRepo("crates/drivers/src/locate/probe.rs").includes("apply_cli_path"), true);
  assert.equal(readRepo("crates/drivers/src/install.rs").includes("apply_cli_path_with_env"), true);
  assert.equal(readRepo("crates/hub/src/accounts/login.rs").includes("apply_cli_path_with_env"), true);

  const rawLeak = /proxy[^;\n]*\{(?:proxy|raw):\?\}/i;
  for (const dir of ["crates/hub/src", "crates/link/src"]) {
    for (const file of walkRsFiles(dir)) {
      const prodOnly = readFileSync(file, "utf8").split("#[cfg(test)]")[0];
      assert.equal(rawLeak.test(prodOnly), false, `raw proxy credential interpolation in ${file}`);
    }
  }
});

test("Guard 3: all 5 plugin providers use ProxyAwareTtlCache and implement forget_status", () => {
  const statusCache = readRepo("crates/plugins/src/status_cache.rs");
  assert.equal(statusCache.includes("(PathBuf, Option<String>)"), true);

  for (const provider of [
    "claude_account.rs",
    "codex_account.rs",
    "codebuddy_account.rs",
    "cursor_account.rs",
    "antigravity_account.rs",
  ]) {
    const src = readRepo(`crates/plugins/src/${provider}`);
    assert.equal(src.includes("ProxyAwareTtlCache"), true, `${provider} missing ProxyAwareTtlCache`);
    assert.equal(src.includes("fn forget_status"), true, `${provider} missing fn forget_status`);
  }
});

// Tokenize declaration syntax, keeping quoted strings atomic and skipping comments.
function eventSourceTokens(source: string): string[] {
  const lexer = /\/\/[^\r\n]*|\/\*|"(?:\\[\s\S]|[^"\\])*"|[A-Za-z_]\w*|::|=>|[^\s]/g;
  const tokens: string[] = [];
  for (let match = lexer.exec(source); match; match = lexer.exec(source)) {
    const token = match[0];
    if (token.startsWith("//")) continue;
    if (token === "/*") {
      // Rust block comments can nest.
      const comment = /\/\*|\*\//g;
      comment.lastIndex = lexer.lastIndex;
      let depth = 1;
      while (depth > 0) {
        const next = comment.exec(source);
        assert.ok(next, "Unclosed block comment in event declaration");
        depth += next[0] === "/*" ? 1 : -1;
      }
      lexer.lastIndex = comment.lastIndex;
      continue;
    }
    tokens.push(token);
  }
  return tokens;
}

const eventDelimiters = new Map([["{", "}"], ["(", ")"], ["[", "]"]]);

function eventBlockEnd(tokens: string[], start: number): number {
  const open = tokens[start];
  const close = eventDelimiters.get(open);
  assert.ok(close, `Invalid event declaration delimiter ${open}`);
  let depth = 0;
  for (let i = start; i < tokens.length; i++) {
    if (tokens[i] === open) depth++;
    if (tokens[i] === close) {
      depth--;
      if (depth === 0) return i;
    }
  }
  assert.fail(`Unclosed event declaration delimiter ${open}`);
}

function eventHeaderEnd(tokens: string[], header: string, atStart = false): number {
  const prefix = eventSourceTokens(header);
  for (let i = 0; i < tokens.length; i++) {
    if (prefix.every((token, offset) => tokens[i + offset] === token)) return i + prefix.length - 1;
    if (atStart) break;
    if (eventDelimiters.has(tokens[i])) i = eventBlockEnd(tokens, i);
  }
  assert.fail(`Cannot locate ${header}`);
}

function takeEventBlock(tokens: string[], header: string, atStart = false) {
  const start = eventHeaderEnd(tokens, header, atStart);
  const end = eventBlockEnd(tokens, start);
  return { body: tokens.slice(start + 1, end), rest: tokens.slice(end + 1) };
}

function splitEventVariants(tokens: string[], separator: string): string[][] {
  const variants: string[][] = [];
  let start = 0;
  for (let i = 0; i < tokens.length; i++) {
    if (eventDelimiters.has(tokens[i])) {
      i = eventBlockEnd(tokens, i);
    } else if (tokens[i] === separator) {
      variants.push(tokens.slice(start, i));
      start = i + 1;
    }
  }
  if (start < tokens.length || separator !== ",") variants.push(tokens.slice(start));
  return variants;
}

function rustEventTypes(kindSource: string, workSource: string): string[] {
  const kind = eventSourceTokens(kindSource);
  const work = eventSourceTokens(workSource);

  // Follow the actual invocation and its private macro's single expansion arm.
  // A different composition must update this guard before it can pass.
  eventHeaderEnd(kind, "mod work;");
  const invocation = takeEventBlock(kind, "work::with_work_events! {");
  const event = takeEventBlock(invocation.body, "pub enum EventKind {");
  assert.deepEqual(event.rest, []);
  const before = takeEventBlock(event.body, "before {", true);
  const after = takeEventBlock(before.rest, "after {", true);
  assert.deepEqual(after.rest, []);

  const macro = takeEventBlock(work, "macro_rules! with_work_events {");
  const matcher = takeEventBlock(macro.body, "(", true);
  assert.deepEqual(matcher.body, eventSourceTokens("$(#[$attr:meta])* $vis:vis enum $name:ident { before { $($before:tt)* } after { $($after:tt)* } }"));
  const expansion = takeEventBlock(matcher.rest, "=> {", true);
  assert.deepEqual(expansion.rest, [";"]);
  const emitted = takeEventBlock(expansion.body, "$(#[$attr])* $vis enum $name {", true);
  assert.deepEqual(emitted.rest, []);
  const beforeSplice = eventSourceTokens("$($before)*");
  const afterSplice = eventSourceTokens("$($after)*");
  assert.deepEqual(emitted.body.slice(0, beforeSplice.length), beforeSplice);
  assert.deepEqual(emitted.body.slice(-afterSplice.length), afterSplice);
  const workVariants = emitted.body.slice(beforeSplice.length, -afterSplice.length);

  return [before.body, workVariants, after.body].flatMap((group) =>
    splitEventVariants(group, ",").map((variant) => {
      // Only a top-level variant's explicit rename defines its wire discriminant.
      const text = variant.join(" ");
      const tag = text.match(/^# \[ serde \( rename = "([^"]+)" \) \] \w+(?: [({]|$)/);
      assert.ok(tag, `EventKind variant without an explicit wire rename: ${text}`);
      return tag[1];
    }),
  );
}

function tsEventTypes(eventSource: string): string[] {
  const event = eventSourceTokens(eventSource);
  const header = takeEventBlock(event, "export type Event = {");
  const union = takeEventBlock(header.rest, "& (", true);
  assert.deepEqual(union.rest, [";"]);
  return splitEventVariants(union.body, "|").map((variant) => {
    const text = variant.join(" ");
    const tag = text.match(/^\{ "type" : "([^"]+)" [,}]/);
    assert.ok(tag, `Event binding variant without a wire discriminant: ${text}`);
    return tag[1];
  });
}

function assertEventWireParity(kindSource: string, workSource: string, eventSource: string): void {
  const rust = rustEventTypes(kindSource, workSource);
  const ts = tsEventTypes(eventSource);
  const rsTypes = new Set(rust);
  const tsTypes = new Set(ts);
  assert.equal(rsTypes.size, rust.length, "Duplicate Rust EventKind wire event type");
  assert.equal(tsTypes.size, ts.length, "Duplicate Event binding wire event type");

  const onlyInRust = [...rsTypes].filter((type) => !tsTypes.has(type));
  const onlyInTs = [...tsTypes].filter((type) => !rsTypes.has(type));
  assert.deepEqual(onlyInRust, [], `Rust EventKind variants missing from packages/protocol/bindings/Event.ts: ${onlyInRust.join(", ")}`);
  assert.deepEqual(onlyInTs, [], `packages/protocol/bindings/Event.ts variants missing from Rust EventKind: ${onlyInTs.join(", ")}`);
  assert.ok(rsTypes.size >= 80);
  assert.equal(rsTypes.has("account.updated"), true);
  assert.equal(rsTypes.has("network.changed"), true);
}

test("Guard 4: Rust EventKind and packages/protocol/bindings/Event.ts share exact bidirectional wire event types", () => {
  assertEventWireParity(
    readRepo("crates/core/src/event/kind.rs"),
    readRepo("crates/core/src/event/kind/work.rs"),
    readRepo("packages/protocol/bindings/Event.ts"),
  );
});

test("Guard 4: wire parity detects a missing variant in either Rust source and in the TS binding", () => {
  const kind = readRepo("crates/core/src/event/kind.rs");
  const work = readRepo("crates/core/src/event/kind/work.rs");
  const binding = readRepo("packages/protocol/bindings/Event.ts");
  const sources = { kind, work };
  const mutations = [
    {
      wire: "device.revoked",
      rust: '#[serde(rename = "device.revoked")]\n            DeviceRevoked { device: crate::Device },',
      ts: ' | { "type": "device.revoked", "data": { device: Device, } }',
      source: "kind",
    },
    {
      wire: "work.created",
      rust: '#[serde(rename = "work.created")]\n            WorkCreated { work: crate::Work },',
      ts: ' | { "type": "work.created", "data": { work: Work, } }',
      source: "work",
    },
    {
      wire: "plugin.changed",
      rust: '#[serde(rename = "plugin.changed")]\n            PluginChanged { name: String },',
      ts: ' | { "type": "plugin.changed", "data": { name: string, } }',
      source: "kind",
    },
  ] as const;
  for (const { wire, rust, ts, source } of mutations) {
    // A commented-out declaration must not be counted as a real variant.
    const mutatedSource = sources[source].replace(rust, `/* ${rust} */`);
    assert.notEqual(mutatedSource, sources[source], wire);
    const missingRust = { ...sources, [source]: mutatedSource };
    const reportsMissing = (message: string) => (error: unknown) => {
      assert.ok(error instanceof assert.AssertionError);
      assert.equal(error.message.split("\n")[0], message);
      assert.deepEqual(error.actual, [wire]);
      assert.deepEqual(error.expected, []);
      return true;
    };
    assert.throws(
      () => assertEventWireParity(missingRust.kind, missingRust.work, binding),
      reportsMissing(`packages/protocol/bindings/Event.ts variants missing from Rust EventKind: ${wire}`),
    );

    const missingTs = binding.replace(ts, "");
    assert.notEqual(missingTs, binding, wire);
    assert.throws(
      () => assertEventWireParity(kind, work, missingTs),
      reportsMissing(`Rust EventKind variants missing from packages/protocol/bindings/Event.ts: ${wire}`),
    );
  }
});

test("Guard 5: GUI shared stores, catalog events, and extracted modules stay intact", () => {
  assert.equal(catalogEvent("cli.install.output"), undefined);
  assert.equal(catalogEvent("account.updated"), "refresh");
  assert.equal(catalogEvent("network.changed"), "refresh");

  const networkTsx = readGui("views/Network.tsx");
  const networkHookTs = readGui("views/useNetworkData.ts");
  assert.equal(networkHookTs.includes("useSharedNetwork"), true);
  assert.equal(networkHookTs.includes("seedNetworkOverview"), true);
  assert.equal((networkTsx + networkHookTs).includes("useState<NetworkOverview>"), false);

  const cliSectionTsx = readGui("views/services/VendorCliSection.tsx");
  assert.equal(cliSectionTsx.includes("useInstallJobs"), true);
  assert.equal(cliSectionTsx.includes("setJobs("), false);

  const servicesTsx = readGui("views/Services.tsx");
  assert.equal(servicesTsx.includes("./services/VendorModelsSection"), true);

  const quotaStoreTs = readGui("lib/quotaStore.ts");
  assert.equal(quotaStoreTs.includes("export function useQuota"), true);
  assert.equal(quotaStoreTs.includes("export function prefetchQuota"), true);

  const settingRowTsx = readGui("ui/SettingRow.tsx");
  assert.equal(settingRowTsx.includes("./SettingRow.module.css"), true);
  const checkRows = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const file = join(dir, entry.name);
      if (entry.isDirectory()) checkRows(file);
      else if (/\.(tsx?|css)$/.test(file) && !/\.test\.tsx?$/.test(file)) {
        assert.doesNotMatch(readFileSync(file, "utf8"), /\bsetting-line\b|\bSettingLabel\b|\.setting-label\b|className="setting-label\b/, file);
      }
    }
  };
  checkRows(srcDir);
});

test("Guard 6: 8-axis CI anti-rot engine passes all structural, complexity, parity, runtime, migration, security, hygiene, and CI wiring checks", () => {
  const out = execFileSync(process.execPath, [join(repoRoot, "scripts/arch-guard.mjs")], {
    cwd: repoRoot,
    encoding: "utf8",
  });
  assert.equal(out.includes("all 8 axes PASS"), true, out);
});

test("Guard 7: zero side-effect .module.css imports and zero global-only CSS Modules (Vite 8 Rolldown drops unbound CSS modules)", () => {
  const walk = (dir: string, out: string[] = []): string[] => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) walk(full, out);
      else out.push(full);
    }
    return out;
  };

  const allFiles = walk(srcDir);
  const codeFiles = allFiles.filter((f) => /\.tsx?$/.test(f) && !/\.test\.tsx?$/.test(f));
  const moduleCssFiles = allFiles.filter((f) => f.endsWith(".module.css"));

  const sideEffectImports: string[] = [];
  const namedImporters = new Map<string, string[]>();

  for (const file of codeFiles) {
    const text = readFileSync(file, "utf8");
    for (const line of text.split("\n")) {
      const bare = /^\s*import\s+["']([^"']+\.module\.css)["']\s*;?/.exec(line);
      if (bare) {
        sideEffectImports.push(`${relative(srcDir, file)} -> ${bare[1]}`);
      }
      const bound = /^\s*import\s+(?:\*\s+as\s+)?\w+\s+from\s+["']([^"']+\.module\.css)["']/.exec(line);
      if (bound) {
        const target = resolve(dirname(file), bound[1]);
        const list = namedImporters.get(target) ?? [];
        list.push(relative(srcDir, file));
        namedImporters.set(target, list);
      }
    }
  }

  assert.deepEqual(
    sideEffectImports,
    [],
    `Side-effect .module.css imports are tree-shaken away by Vite 8 in production builds:\n${sideEffectImports.join("\n")}`,
  );

  const orphanOrGlobalOnly: string[] = [];
  for (const modFile of moduleCssFiles) {
    const rel = relative(srcDir, modFile);
    const importers = namedImporters.get(modFile) ?? [];
    const stripped = readFileSync(modFile, "utf8")
      .replace(/\/\*[\s\S]*?\*\//g, "")
      .replace(/:global\([^)]*\)/g, "");
    const hasLocalClass = /(?:^|[\s,}])\.[a-zA-Z_][a-zA-Z0-9_-]*/.test(stripped);
    if (importers.length === 0 || !hasLocalClass) {
      orphanOrGlobalOnly.push(`${rel} (namedImporters=${importers.length}, hasLocalClass=${hasLocalClass})`);
    }
  }

  assert.deepEqual(
    orphanOrGlobalOnly,
    [],
    `Every .module.css must declare local classes and have a named JS importer (move shared global primitives to styles/*.css):\n${orphanOrGlobalOnly.join("\n")}`,
  );
});

test("Guard 8: zero undefined CSS Module properties and zero orphaned global rules targeting camelCase-renamed module classes", () => {
  const walk = (dir: string, out: string[] = []): string[] => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) walk(full, out);
      else out.push(full);
    }
    return out;
  };

  const parseModuleLocals = (cssText: string): Set<string> => {
    const s = cssText.replace(/\/\*[\s\S]*?\*\//g, "");
    const locals = new Set<string>();
    const stack: ("at" | "rule")[] = [];
    let buf = "";
    for (let i = 0; i < s.length; i++) {
      const ch = s[i];
      if (ch === "{") {
        const header = buf.trim();
        buf = "";
        if (header.startsWith("@")) {
          stack.push("at");
        } else {
          stack.push("rule");
          let h = header;
          while (h.includes(":global(")) {
            const idx = h.indexOf(":global(");
            let depth = 1;
            let j = idx + 8;
            while (j < h.length && depth > 0) {
              if (h[j] === "(") depth++;
              else if (h[j] === ")") depth--;
              j++;
            }
            h = `${h.slice(0, idx)} ${h.slice(j)}`;
          }
          for (const m of h.matchAll(/\.([a-zA-Z_][a-zA-Z0-9_-]*)/g)) locals.add(m[1]);
        }
      } else if (ch === "}") {
        buf = "";
        stack.pop();
      } else if (ch === ";") {
        buf = "";
      } else if (!stack.length || stack[stack.length - 1] === "at") {
        buf += ch;
      }
    }
    return locals;
  };

  const allFiles = walk(srcDir);
  const codeFiles = allFiles.filter((f) => /\.tsx?$/.test(f) && !/\.test\.tsx?$/.test(f));
  const moduleCssFiles = allFiles.filter((f) => f.endsWith(".module.css"));
  const plainStyleFiles = allFiles.filter((f) => relative(srcDir, f).startsWith("styles/") && f.endsWith(".css"));

  const localsByFile = new Map<string, Set<string>>();
  const allLocals = new Set<string>();
  for (const mf of moduleCssFiles) {
    const locals = parseModuleLocals(readFileSync(mf, "utf8"));
    localsByFile.set(mf, locals);
    for (const c of locals) allLocals.add(c);
  }

  const undefinedProps: string[] = [];
  let allCode = "";
  for (const cf of codeFiles) {
    const txt = readFileSync(cf, "utf8");
    allCode += `\n${txt}`;
    for (const m of txt.matchAll(/^\s*import\s+(\w+)\s+from\s+["']([^"']+\.module\.css)["']/gm)) {
      const ident = m[1];
      const target = resolve(dirname(cf), m[2]);
      const allowed = localsByFile.get(target);
      if (!allowed) continue;
      for (const pm of txt.matchAll(new RegExp(`\\b${ident}\\.([a-zA-Z_][a-zA-Z0-9_-]*)`, "g"))) {
        if (!allowed.has(pm[1])) {
          undefinedProps.push(`${relative(srcDir, cf)}: ${ident}.${pm[1]} not in ${relative(srcDir, target)}`);
        }
      }
    }
  }
  assert.deepEqual(undefinedProps, [], `Undefined CSS Module class accesses:\n${undefinedProps.join("\n")}`);

  const kebabToCamel = (k: string) => k.replace(/-([a-z0-9])/g, (_, c: string) => c.toUpperCase());
  const commonGlobals = new Set(["hover", "focus", "active", "disabled", "empty", "open", "live", "warn", "danger", "ok", "muted", "small", "ghost", "primary", "icon", "chip", "mono", "wide", "narrow", "dark", "light"]);
  const orphanedGlobalRules: string[] = [];

  for (const cf of [...plainStyleFiles, ...moduleCssFiles]) {
    const raw = readFileSync(cf, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    const scanText = cf.endsWith(".module.css")
      ? [...raw.matchAll(/:global\(([^)]*)\)/g)].map((m) => m[1]).join("\n")
      : raw.replace(/[a-zA-Z-]+\s*:\s*[^;{}]+;?/g, "");
    const seen = new Set<string>();
    for (const m of scanText.matchAll(/\.([a-z][a-z0-9-]{2,})/g)) {
      const cls = m[1];
      if (!cls.includes("-") || commonGlobals.has(cls) || seen.has(cls)) continue;
      seen.add(cls);
      const literalRe = new RegExp(`["'\`\\s\\.]${cls.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}["'\`\\s\\.$]`);
      if (literalRe.test(allCode)) continue;
      const camel = kebabToCamel(cls);
      if (allLocals.has(camel)) {
        orphanedGlobalRules.push(`${relative(srcDir, cf)}: .${cls} orphaned (renamed to .${camel} in CSS Module)`);
      }
    }
  }
  assert.deepEqual(
    orphanedGlobalRules,
    [],
    `Orphaned global CSS selectors targeting classes renamed to CSS Module camelCase:\n${orphanedGlobalRules.join("\n")}`,
  );
});
