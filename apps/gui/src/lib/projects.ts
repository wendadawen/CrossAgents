// The project a workspace belongs to (`GET /v1/projects`).

import type { ProjectInfo } from "@bindings/ProjectInfo";

export type { ProjectInfo };

/** A path as a workspace key: separators unified, no trailing slash, lower case. */
const pathKey = (path: string) => path.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();

/**
 * The project a workspace belongs to. A project's records are keyed by `Project.id`, not by
 * the directory it works in, so the client looks the directory up among the project's
 * checkouts first.
 */
export function projectForWorkspace(projects: ProjectInfo[] | undefined, workspace: string): ProjectInfo | undefined {
  if (!workspace) return undefined;
  const key = pathKey(workspace);
  return projects?.find((project) => project.paths.some((at) => pathKey(at.path) === key));
}
