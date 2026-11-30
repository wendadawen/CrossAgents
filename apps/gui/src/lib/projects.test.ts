import assert from "node:assert/strict";
import test from "node:test";
import type { ProjectInfo } from "@bindings/ProjectInfo";
import { projectForWorkspace } from "./projects.ts";

const project = (id: string, ...paths: string[]) => ({ id, paths: paths.map((path) => ({ path })) }) as unknown as ProjectInfo;

test("a workspace belongs to the project that has it as a checkout", () => {
  const projects = [project("p1", "C:\\Work\\One"), project("p2", "/home/me/two")];
  assert.equal(projectForWorkspace(projects, "c:/work/one")?.id, "p1");
  assert.equal(projectForWorkspace(projects, "C:\\Work\\One\\")?.id, "p1");
  assert.equal(projectForWorkspace(projects, "/home/me/two")?.id, "p2");
  assert.equal(projectForWorkspace(projects, "c:/work/three"), undefined);
  assert.equal(projectForWorkspace(undefined, "c:/work/one"), undefined);
  assert.equal(projectForWorkspace(projects, ""), undefined);
});
