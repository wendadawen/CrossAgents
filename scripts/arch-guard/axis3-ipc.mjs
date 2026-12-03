import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  DEFAULT_ROOT,
  findMatchingDelim,
  isRustTestFile,
  rustProdCode,
  snakeToCamel,
  splitTopLevel,
  stripComments,
  walkFiles,
} from "./common.mjs";

function parseRustTauriCommands(root, rustSrcDir) {
  const files = walkFiles(root, rustSrcDir, (p) => p.endsWith(".rs") && !isRustTestFile(p));
  const registered = new Set();
  const commands = new Map();

  for (const f of files) {
    const clean = stripComments(rustProdCode(readFileSync(resolve(root, f), "utf8")), { rust: true });

    // Registered commands in tauri::generate_handler![ ... ]
    const handlerRe = /tauri::generate_handler!\s*\[([\s\S]*?)\]/g;
    let hm;
    while ((hm = handlerRe.exec(clean)) !== null) {
      for (const rawEntry of hm[1].split(",")) {
        const entry = rawEntry.trim();
        if (!entry) continue;
        const cmdName = entry.split("::").pop()?.trim();
        if (cmdName) registered.add(cmdName);
      }
    }

    // #[tauri::command] fn definitions
    const cmdAttrRe = /#\[tauri::command(?:\(([^)]*)\))?\]/g;
    let am;
    while ((am = cmdAttrRe.exec(clean)) !== null) {
      const attrArgs = am[1] ?? "";
      const keepSnake = /rename_all\s*=\s*"snake_case"/.test(attrArgs);
      let pos = am.index + am[0].length;
      // Skip whitespace and any intervening #[...] attributes
      while (pos < clean.length) {
        while (pos < clean.length && /\s/.test(clean[pos])) pos++;
        if (clean[pos] === "#" && clean[pos + 1] === "[") {
          const endAttr = findMatchingDelim(clean, pos + 1, "[", "]", { rust: true });
          if (endAttr === -1) break;
          pos = endAttr + 1;
          continue;
        }
        break;
      }
      const fnMatch = clean
        .slice(pos)
        .match(/^(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([a-zA-Z_][a-zA-Z0-9_]*)\s*(?:<[^>]*>)?\s*\(/);
      if (!fnMatch) continue;
      const fnName = fnMatch[1];
      const openParen = pos + fnMatch[0].length - 1;
      const closeParen = findMatchingDelim(clean, openParen, "(", ")", { rust: true });
      if (closeParen === -1) continue;

      const paramList = clean.slice(openParen + 1, closeParen);
      const params = new Map();
      for (const rawParam of splitTopLevel(paramList, ",", { trackAngles: true, rust: true })) {
        let p = rawParam.trim();
        if (!p) continue;
        // Strip leading parameter attributes like #[allow(...)]
        while (p.startsWith("#[")) {
          const end = findMatchingDelim(p, 1, "[", "]", { rust: true });
          if (end === -1) break;
          p = p.slice(end + 1).trim();
        }
        const colonIdx = p.indexOf(":");
        if (colonIdx === -1) continue;
        const rustName = p.slice(0, colonIdx).trim().replace(/^mut\s+/, "").trim();
        const rustType = p.slice(colonIdx + 1).trim();
        const cleanType = rustType.replace(/^&(?:'[a-zA-Z0-9_]+\s+)?(?:mut\s+)?/, "").trim();
        if (/^(?:(?:tauri::)?(?:ipc::)?)(?:State|AppHandle|Window|Webview|WebviewWindow|Request)\b/.test(cleanType)) {
          continue;
        }
        const optional = /^(?:(?:std|core)::option::)?Option\s*</.test(cleanType);
        const jsName = keepSnake ? rustName : snakeToCamel(rustName);
        params.set(jsName, { rustName, optional, type: rustType });
      }
      commands.set(fnName, { file: f, params });
    }
  }

  return { registered, commands };
}

function parseTsIpcCalls(src, fnNames) {
  const clean = stripComments(src, { backticks: true });
  const calls = [];
  const fnRe = new RegExp(`\\b(${fnNames.join("|")})\\b`, "g");
  let m;
  while ((m = fnRe.exec(clean)) !== null) {
    // Skip function declarations like `function switchConnection(...)`
    const before = clean.slice(Math.max(0, m.index - 20), m.index);
    if (/\bfunction\s+$/.test(before)) continue;

    let pos = m.index + m[0].length;
    while (pos < clean.length && /\s/.test(clean[pos])) pos++;
    if (clean[pos] === "<") {
      const endGeneric = findMatchingDelim(clean, pos, "<", ">", { ignoreArrowGt: true });
      if (endGeneric === -1) continue;
      pos = endGeneric + 1;
      while (pos < clean.length && /\s/.test(clean[pos])) pos++;
    }
    if (clean[pos] !== "(") continue;
    const closeParen = findMatchingDelim(clean, pos, "(", ")");
    if (closeParen === -1) continue;

    const args = splitTopLevel(clean.slice(pos + 1, closeParen), ",").map((s) => s.trim());
    const cmdMatch = args[0]?.match(/^["']([^"']+)["']$/);
    if (!cmdMatch) continue;
    const command = cmdMatch[1];

    const second = args[1] ?? "";
    const keys = new Set();
    let hasSpread = false;
    if (second === "") {
      // No args object passed (equivalent to {})
    } else if (second.startsWith("{") && second.endsWith("}")) {
      const entries = splitTopLevel(second.slice(1, -1), ",");
      for (const rawEntry of entries) {
        const entry = rawEntry.trim();
        if (!entry) continue;
        if (entry.startsWith("...")) {
          hasSpread = true;
          continue;
        }
        const kv = entry.match(/^(?:["']([^"']+)["']|([A-Za-z_$][A-Za-z0-9_$]*))\s*:/);
        if (kv) {
          keys.add(kv[1] || kv[2]);
          continue;
        }
        const short = entry.match(/^([A-Za-z_$][A-Za-z0-9_$]*)$/);
        if (short) keys.add(short[1]);
      }
    } else {
      // Forwarding wrapper with a dynamic args identifier
      continue;
    }

    calls.push({ fn: m[1], command, keys, hasSpread });
  }
  return calls;
}

/**
 * Axis 3d: Statically verifies TS->Rust Tauri IPC command names and parameter contracts
 * across both Desktop (`tauriBridge.ts` <-> `apps/desktop/src-tauri/src`) and Android
 * (`nativeBridge.ts` and `platform/media.ts` <-> `apps/mobile/src-tauri/src`).
 */
export function checkTauriIpcContracts(root = DEFAULT_ROOT) {
  const pairs = [
    {
      label: "desktop",
      rustDir: "apps/desktop/src-tauri/src",
      tsFiles: ["apps/gui/src/tauriBridge.ts"],
      fnNames: ["invoke", "switchConnection", "changeConnection"],
    },
    {
      label: "android",
      rustDir: "apps/mobile/src-tauri/src",
      tsFiles: ["apps/gui/src/remote/nativeBridge.ts", "apps/gui/src/platform/media.ts"],
      fnNames: ["invoke"],
    },
  ];

  const failures = [];
  let checkedCalls = 0;
  const counts = {};

  for (const pair of pairs) {
    const absRust = resolve(root, pair.rustDir);
    if (!existsSync(absRust)) {
      failures.push(`IPC contract (${pair.label}): missing '${pair.rustDir}'`);
      continue;
    }
    const { registered, commands } = parseRustTauriCommands(root, pair.rustDir);
    const calls = [];
    for (const tsFile of pair.tsFiles) {
      const absTs = resolve(root, tsFile);
      if (!existsSync(absTs)) {
        failures.push(`IPC contract (${pair.label}): missing '${tsFile}'`);
        continue;
      }
      const fileCalls = parseTsIpcCalls(readFileSync(absTs, "utf8"), pair.fnNames);
      if (fileCalls.length === 0) {
        failures.push(`IPC contract (${pair.label}): no static IPC calls found in ${tsFile}`);
      }
      calls.push(...fileCalls.map(call => ({ ...call, tsFile })));
    }
    counts[pair.label] = { registered: registered.size, calls: calls.length };

    if (registered.size === 0) {
      failures.push(`IPC contract (${pair.label}): no commands found in tauri::generate_handler! under ${pair.rustDir}`);
    }
    for (const cmd of registered) {
      if (!commands.has(cmd)) {
        failures.push(`IPC contract (${pair.label}): handler '${cmd}' in generate_handler! has no matching #[tauri::command] fn`);
      }
    }

    for (const call of calls) {
      checkedCalls++;
      if (!registered.has(call.command)) {
        failures.push(`IPC contract (${pair.label}): ${call.tsFile} invokes '${call.command}', which is not registered in tauri::generate_handler!`);
        continue;
      }
      const def = commands.get(call.command);
      if (!def || call.hasSpread) continue;

      for (const [jsName, param] of def.params) {
        if (!param.optional && !call.keys.has(jsName)) {
          failures.push(
            `IPC contract (${pair.label}): ${call.tsFile} invokes '${call.command}' missing required param '${jsName}' (Rust: ${param.rustName}: ${param.type})`,
          );
        }
      }
      for (const key of call.keys) {
        if (!def.params.has(key)) {
          failures.push(
            `IPC contract (${pair.label}): ${call.tsFile} invokes '${call.command}' with unknown param '${key}' (expected: [${[...def.params.keys()].join(", ")}])`,
          );
        }
      }
    }
  }

  return { ok: failures.length === 0, failures, checkedCalls, counts };
}
