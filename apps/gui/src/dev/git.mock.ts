// Compact mock repository for Git view (`#/settings/git`) in `preview:mock`.
import type { ChangesResponse } from "@bindings/ChangesResponse";
import type { GitBranch } from "@bindings/GitBranch";
import type { GitBranchesResponse } from "@bindings/GitBranchesResponse";
import type { GitCommitResponse } from "@bindings/GitCommitResponse";
import type { GitGraph } from "@bindings/GitGraph";
import type { GitGraphRef } from "@bindings/GitGraphRef";
import type { GitStatusResponse } from "@bindings/GitStatusResponse";
import { REPO } from "./fixtures";

export const GIT_ROOT = REPO;
const sha = (seed: string) => (seed + "0123456789abcdef".repeat(3)).slice(0, 40);
const minutesAgo = (m: number) => new Date(Date.now() - m * 60_000).toISOString();

const C = { merge: sha("a7e3c91d"), feat: sha("c19f7a3e"), rel: sha("1a9e5c27"), init: sha("3e7b9a15") };
const COMMITS = [
  { sha: C.merge, parents: [C.rel, C.feat], subject: "Merge branch 'feature/cart'", body: "Cart totals landed.", author: "Alice Chen", minutes: 35, diff: "diff --git a/src/cart.ts b/src/cart.ts\nnew file mode 100644\n--- /dev/null\n+++ b/src/cart.ts\n@@ -0,0 +1,2 @@\n+export const total = (xs: number[]) => xs.reduce((a, b) => a + b, 0);\n" },
  { sha: C.feat, parents: [C.rel], subject: "cart: compute totals", author: "Alice Chen", minutes: 120, diff: "diff --git a/src/cart.ts b/src/cart.ts\n--- a/src/cart.ts\n+++ b/src/cart.ts\n@@ -1 +1 @@\n-export const total = () => 0;\n+export const total = (xs: number[]) => xs.reduce((a, b) => a + b, 0);\n" },
  { sha: C.rel, parents: [C.init], subject: "release 0.3.0", author: "Bob Li", minutes: 60 * 24, diff: "diff --git a/package.json b/package.json\n--- a/package.json\n+++ b/package.json\n@@ -1 +1 @@\n-\"version\":\"0.2.4\"\n+\"version\":\"0.3.0\"\n" },
  { sha: C.init, parents: [], subject: "initial commit", author: "Alice Chen", minutes: 60 * 24 * 5, diff: "diff --git a/README.md b/README.md\nnew file mode 100644\n--- /dev/null\n+++ b/README.md\n@@ -0,0 +1 @@\n+# shop\n" },
];

const REFS: GitGraphRef[] = [
  { name: "HEAD", kind: "head", sha: C.merge },
  { name: "main", kind: "local", sha: C.merge },
  { name: "feature/cart", kind: "local", sha: C.feat },
  { name: "origin/main", kind: "remote", sha: C.rel },
  { name: "v0.3.0", kind: "tag", sha: C.rel },
];

const BRANCHES: GitBranch[] = [
  { name: "main", remote: false, sha: C.merge, upstream: "origin/main", ahead: 2, behind: 0, current: true },
  { name: "feature/cart", remote: false, sha: C.feat, ahead: 0, behind: 0, current: false },
  { name: "origin/main", remote: true, sha: C.rel, ahead: 0, behind: 0, current: false },
];

export function mockGit(pathname: string, params: URLSearchParams, roots: string[]): { status: number; body: unknown } | undefined {
  if (!pathname.startsWith("/v1/git/")) return undefined;
  const err = (status: number, code: string, message: string) => ({ status, body: { error: { code, message } } });
  const path = (params.get("path") ?? "").replace(/\\/g, "/").replace(/\/+$/, "");
  if (!path) return err(400, "bad_request", "give the path of a project");
  if (!roots.some((r) => r.replace(/\\/g, "/").replace(/\/+$/, "") === path)) return err(403, "forbidden", `${path} is not a project the hub knows`);
  if (path !== GIT_ROOT) return err(409, "conflict", `${path} is not a git repository`);

  if (pathname === "/v1/git/status") {
    const body: GitStatusResponse = { root: GIT_ROOT, head: C.merge, branch: "main", upstream: "origin/main", ahead: 2, behind: 0, entries: [{ path: "src/cart.ts", index: "unchanged", worktree: "modified", untracked: false, conflicted: false }] };
    return { status: 200, body };
  }
  if (pathname === "/v1/git/branches") {
    const body: GitBranchesResponse = { root: GIT_ROOT, branches: BRANCHES, head: "main", head_sha: C.merge };
    return { status: 200, body };
  }
  if (pathname === "/v1/git/graph") {
    const limit = Number(params.get("limit") ?? 200);
    const commits = COMMITS.slice(0, limit).map((c) => ({ sha: c.sha, parents: c.parents, subject: c.subject, author: c.author, time: minutesAgo(c.minutes), refs: REFS.filter((r) => r.sha === c.sha).map((r) => r.name) }));
    const body: GitGraph = { root: GIT_ROOT, refs: REFS, commits, truncated: COMMITS.length > limit };
    return { status: 200, body };
  }
  const m = pathname.match(/^\/v1\/git\/commits\/([^/]+)(\/diff)?$/);
  if (m) {
    const found = COMMITS.find((c) => c.sha === decodeURIComponent(m[1]));
    if (!found) return err(404, "not_found", "commit not found");
    if (!m[2]) {
      const body: GitCommitResponse = { root: GIT_ROOT, sha: found.sha, parents: found.parents, author: found.author, author_email: "dev@example.com", time: minutesAgo(found.minutes), subject: found.subject, message: found.body ? `${found.subject}\n\n${found.body}` : found.subject };
      return { status: 200, body };
    }
    const body: ChangesResponse = { base: found.parents[0] ?? "", head: found.sha, diff: found.diff, truncated: false };
    return { status: 200, body };
  }
  return err(404, "not_found", `${pathname} not found`);
}
