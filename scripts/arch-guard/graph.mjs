import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { posix, resolve } from "node:path";
import { stripComments, walkFiles } from "./common.mjs";

export function resolveTsImport(fileSet, fromFile, spec) {
  if (!spec.startsWith(".")) return null;
  const base = posix.normalize(posix.join(posix.dirname(fromFile), spec));
  for (const candidate of [
    base,
    `${base}.ts`,
    `${base}.tsx`,
    `${base}.d.ts`,
    `${base}/index.ts`,
    `${base}/index.tsx`,
    `${base}/index.d.ts`,
  ]) {
    if (fileSet.has(candidate)) return candidate;
  }
  return null;
}

export function extractImportSpecifiers(src) {
  const clean = stripComments(src, { backticks: true });
  const specs = [];
  const importRe = /(?:import|export)\s+(?:type\s+)?(?:[^"';]*?\s+from\s+)?["']([^"']+)["']|import\(\s*["']([^"']+)["']\s*\)/g;
  let m;
  while ((m = importRe.exec(clean)) !== null) {
    const spec = m[1] || m[2];
    if (spec) specs.push(spec);
  }
  return { clean, specs };
}

export function parseTsImports(src, fileSet, fromFile) {
  const { specs } = extractImportSpecifiers(src);
  const deps = new Set();
  for (const spec of specs) {
    const target = resolveTsImport(fileSet, fromFile, spec);
    if (target && target !== fromFile) deps.add(target);
  }
  return deps;
}

export function loadCrateGraph(root, requireCargo) {
  try {
    const raw = execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    });
    const meta = JSON.parse(raw);
    const wsIds = new Set(meta.workspace_members);
    const graph = new Map();
    for (const pkg of meta.packages) {
      if (!wsIds.has(pkg.id)) continue;
      const normal = new Set();
      const all = new Set();
      for (const dep of pkg.dependencies) {
        if (!dep.path) continue;
        all.add(dep.name);
        if (!dep.kind || dep.kind === "normal") normal.add(dep.name);
      }
      graph.set(pkg.name, { normal, all });
    }
    return { source: "cargo-metadata", graph };
  } catch (err) {
    if (requireCargo || err?.code !== "ENOENT") {
      throw new Error(`cargo metadata failed: ${err?.message ?? err}`);
    }
    // Fallback for JS-only CI runners without Rust toolchain installed.
    const graph = new Map();
    const tomls = walkFiles(root, "crates", (p) => /^crates\/[^/]+\/Cargo\.toml$/.test(p));
    for (const rel of tomls) {
      const txt = readFileSync(resolve(root, rel), "utf8");
      // Standalone workspaces (the link-wasm target) are not root workspace members.
      if (/^\s*\[workspace\]\s*$/m.test(txt)) continue;
      const nameMatch = txt.match(/^\s*name\s*=\s*"([^"]+)"/m);
      if (!nameMatch) continue;
      const normal = new Set();
      const all = new Set();
      let section = "";
      for (const line of txt.split("\n")) {
        const sec = line.match(/^\s*\[([^\]]+)\]/);
        if (sec) {
          section = sec[1];
          continue;
        }
        const dep = line.match(/^\s*(crossagents-[a-z0-9-]+)\s*=/);
        if (!dep) continue;
        if (section === "dependencies") {
          normal.add(dep[1]);
          all.add(dep[1]);
        } else if (section === "dev-dependencies" || section === "build-dependencies") {
          all.add(dep[1]);
        }
      }
      graph.set(nameMatch[1], { normal, all });
    }
    return { source: "cargo-toml-fallback", graph };
  }
}

export function buildGuiGraph(root) {
  const allTsFiles = walkFiles(root, "apps/gui/src", (p) => /\.tsx?$/.test(p));
  const fileSet = new Set(allTsFiles);
  const adj = new Map();
  const rev = new Map();
  for (const f of allTsFiles) {
    adj.set(f, new Set());
    rev.set(f, new Set());
  }
  for (const f of allTsFiles) {
    const src = readFileSync(resolve(root, f), "utf8");
    const deps = parseTsImports(src, fileSet, f);
    for (const target of deps) {
      adj.get(f).add(target);
      rev.get(target).add(f);
    }
  }
  return { allTsFiles, adj, rev };
}

export function tarjanScc(nodes, adj, prodSet) {
  let index = 0;
  const indices = new Map();
  const lowlink = new Map();
  const onStack = new Set();
  const stack = [];
  const sccs = [];

  const strongconnect = (v) => {
    indices.set(v, index);
    lowlink.set(v, index);
    index++;
    stack.push(v);
    onStack.add(v);
    for (const w of adj.get(v) || []) {
      if (!prodSet.has(w)) continue;
      if (!indices.has(w)) {
        strongconnect(w);
        lowlink.set(v, Math.min(lowlink.get(v), lowlink.get(w)));
      } else if (onStack.has(w)) {
        lowlink.set(v, Math.min(lowlink.get(v), indices.get(w)));
      }
    }
    if (lowlink.get(v) === indices.get(v)) {
      const comp = [];
      let w;
      do {
        w = stack.pop();
        onStack.delete(w);
        comp.push(w);
      } while (w !== v);
      if (comp.length > 1) sccs.push(comp.sort());
    }
  };

  for (const v of nodes) {
    if (!indices.has(v)) strongconnect(v);
  }
  return sccs;
}
