// The Git page's project picker: which directories count as the user's projects, and how each
// one is labelled in the picker. Internal directories (CrossAgents' own chats/worktrees under a
// `.crossagents` folder, wherever the home directory is) are never projects.

/** Normalise a path for comparison: forward slashes, no trailing slash, case-insensitive. */
export function normPath(p: string): string {
  return p.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
}

/** True when two paths name the same directory. */
export const samePath = (a: string, b: string): boolean => normPath(a) === normPath(b);

/** True for CrossAgents' internal directories: any path with a `/.crossagents/` segment. */
export function isInternalPath(p: string): boolean {
  return normPath(p).includes("/.crossagents/");
}

/** The user's real projects: drops internal directories and repeats, keeps the order. */
export function projectRepos(paths: string[]): string[] {
  const out: string[] = [];
  for (const p of paths) {
    if (!p || isInternalPath(p)) continue;
    if (!out.some((q) => samePath(p, q))) out.push(p);
  }
  return out;
}

/** The project to show: the picked one when it is a real project (or outside the list), else the first real one. */
export function pickProject(picked: string | undefined, repos: string[]): string | undefined {
  if (picked && !isInternalPath(picked)) return picked;
  return repos[0];
}

/** The path split into its non-empty segments. */
function segments(p: string): string[] {
  return p.split(/[\\/]+/).filter(Boolean);
}

export type RepoOption = { path: string; label: string };

/**
 * One short label per project: its last directory name, and when two projects share that name,
 * its parent directory is added (`parent/name`). Still ambiguous, it falls back to the full path.
 */
export function repoOptions(repos: string[]): RepoOption[] {
  const name = (p: string, depth: number) => {
    const segs = segments(p);
    if (segs.length === 0) return p;
    return segs.slice(Math.max(0, segs.length - depth)).join("/");
  };
  const count = (labels: string[]) => {
    const n = new Map<string, number>();
    for (const l of labels) n.set(l, (n.get(l) ?? 0) + 1);
    return n;
  };
  const collides = (labels: string[]) => {
    const n = count(labels);
    return labels.map((l) => (n.get(l) ?? 0) > 1);
  };
  // Lengthen only the colliding labels, one level at a time, until they differ or run out of parents.
  let depth = 1;
  let labels = repos.map((p) => name(p, depth));
  for (let hit = collides(labels); hit.includes(true) && depth < 64; hit = collides(labels)) {
    const next = repos.map((p, i) => (hit[i] ? name(p, depth + 1) : labels[i]));
    if (next.every((l, i) => l === labels[i])) break;
    depth += 1;
    labels = next;
  }
  const still = collides(labels);
  return repos.map((p, i) => ({ path: p, label: still[i] ? p : labels[i] }));
}
