// How a run is carried out (RunMode, docs/ARCHITECTURE.md): the three questions the GUI asks of it.

import type { Run } from "@bindings/Run";

/** The lead works in a checkout of the hub's own: a branch, diffs and a merge back to the base branch. */
export const worksInCheckout = (run: Run): boolean => run.mode?.vcs === "git" && run.mode?.lead === "worktree";

/** The workspace is a git repository (whoever's checkout it is): there are commits to look at. */
export const isVersionedRun = (run: Run): boolean => run.mode?.vcs === "git";

/** The lead works directly in the person's own directory. */
export const leadsInPlace = (run: Run): boolean => run.mode?.lead === "in_place";
