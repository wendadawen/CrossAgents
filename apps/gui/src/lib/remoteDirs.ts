import type { ListDirsResponse } from "@bindings/ListDirsResponse";
import { api } from "../api";

/** Lists subdirectories for the active host so UI pickers do not import `api` directly. */
export function listDirs(path?: string): Promise<ListDirsResponse> {
  return api.listDirs(path);
}
