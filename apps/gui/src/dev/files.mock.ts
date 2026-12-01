// Compact mock workspace for FileViewer in `preview:mock`.
import type { FileContentResponse } from "@bindings/FileContentResponse";
import type { FileEntry } from "@bindings/FileEntry";
import type { FileSearchResponse } from "@bindings/FileSearchResponse";
import type { FileStatusEntry } from "@bindings/FileStatusEntry";
import type { FileStatusResponse } from "@bindings/FileStatusResponse";
import type { FileTreeResponse } from "@bindings/FileTreeResponse";
import type { ResolvedPath } from "@bindings/ResolvedPath";

export const FILES_ROOT = "C:/work/notes";

type MockFile = { text: string } | { binary: number } | { big: number };

const FILES: Record<string, MockFile> = {
  "README.md": { text: "# notes\n\nMinimal markdown notes CLI.\n" },
  "Cargo.toml": { text: "[package]\nname = \"notes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n" },
  "crates/cli/src/main.rs": {
    text: "use clap::Parser;\n\n#[derive(Parser)]\nstruct Args {\n    #[arg(long)]\n    json: bool,\n}\n\nfn main() {\n    let args = Args::parse();\n    println!(\"{}\", args.json);\n}\n",
  },
  "docs/cli.md": { text: "# notes CLI\n\n`notes list --json` prints one JSON line per note.\n" },
  "docs/RELEASE.md": { text: "# Release\n\n1. Run tests\n2. Tag release\n" },
  "assets/logo.png": { binary: 4096 },
  "node_modules/vite/package.json": { text: "{\"name\":\"vite\"}\n" },
};

const IGNORED = /^(target|node_modules)(\/|$)/;
const sizeOf = (f: MockFile) => ("text" in f ? new TextEncoder().encode(f.text).length : "binary" in f ? f.binary : f.big);
const isDir = (path: string) => Object.keys(FILES).some((p) => p.startsWith(path + "/"));

function normalize(input: string): string | undefined {
  let p = input.replace(/\\/g, "/");
  const root = FILES_ROOT.toLowerCase();
  if (/^([a-zA-Z]:\/|\/)/.test(p)) {
    if (!p.toLowerCase().startsWith(root)) return undefined;
    p = p.slice(root.length);
  }
  return p.replace(/^\/+/, "").replace(/^(\.\/)+/, "").replace(/\/+$/, "");
}

export function mockTree(path: string, all: boolean): FileTreeResponse | undefined {
  const dir = normalize(path) ?? "";
  if (dir && !isDir(dir)) return undefined;
  const prefix = dir ? dir + "/" : "";
  const seen = new Map<string, FileEntry>();
  for (const [p, f] of Object.entries(FILES)) {
    if (!p.startsWith(prefix)) continue;
    const rest = p.slice(prefix.length);
    const name = rest.split("/")[0];
    const full = prefix + name;
    const ignored = IGNORED.test(full);
    if ((ignored && !all) || seen.has(name)) continue;
    seen.set(name, rest.includes("/") ? { name, path: full, kind: "dir", ignored } : { name, path: full, kind: "file", size: sizeOf(f), ignored });
  }
  const entries = [...seen.values()].sort((a, b) => (a.kind === "dir" ? 0 : 1) - (b.kind === "dir" ? 0 : 1) || a.name.localeCompare(b.name));
  return { root: FILES_ROOT, path: dir, entries };
}

export function mockContent(path: string): FileContentResponse | undefined {
  const p = normalize(path);
  const f = p !== undefined ? FILES[p] : undefined;
  if (!p || !f) return undefined;
  const base = { path: p, abs_path: `${FILES_ROOT}/${p}`, size: sizeOf(f) };
  if ("binary" in f) return { ...base, binary: true, truncated: false };
  if ("big" in f) return { ...base, binary: false, truncated: true, text: "" };
  return { ...base, binary: false, truncated: false, text: f.text };
}

export function mockResolve(paths: string[]): ResolvedPath[] {
  return paths.slice(0, 200).map((input) => {
    const p = normalize(input);
    if (!p) return { input };
    if (FILES[p]) return { input, path: p, abs_path: `${FILES_ROOT}/${p}`, kind: "file" };
    if (isDir(p)) return { input, path: p, abs_path: `${FILES_ROOT}/${p}`, kind: "dir" };
    return { input };
  });
}

const CHANGES: FileStatusEntry[] = [
  { path: "crates/cli/src/main.rs", change: "modified" },
  { path: "docs/cli.md", change: "modified" },
];

export const mockStatus = (): FileStatusResponse => ({ root: FILES_ROOT, git: true, entries: CHANGES });

export function mockSearch(query: string, all: boolean): FileSearchResponse {
  const needle = query.trim().toLowerCase();
  if (!needle) return { root: FILES_ROOT, paths: [], truncated: false };
  const paths = Object.keys(FILES).filter((p) => (!IGNORED.test(p) || all) && p.toLowerCase().includes(needle)).sort();
  return { root: FILES_ROOT, paths: paths.slice(0, 200), truncated: paths.length > 200 };
}
