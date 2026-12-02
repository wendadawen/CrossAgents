import { useEffect, useState } from "react";
import { wsKey } from "../../lib/projectView";
import { selectWorkspace } from "../../state/workspace";
import type { WorkspaceOption } from "./model";

export const sameWorkspacePath = (a: string, b: string) => wsKey(a) === wsKey(b);

export function useHomePath(input: { scope: string; list: readonly WorkspaceOption[] }) {
  const [folder, setFolder] = useState<string>();
  const [pathEntry, setPathEntry] = useState(false);
  const [dirPickerOpen, setDirPickerOpen] = useState(false);
  const [manualPath, setManualPath] = useState("");

  useEffect(() => {
    setFolder(undefined);
  }, [input.scope]);

  const applySelectedDir = (dir: string) => {
    const known = input.list.find((w) => w.key === wsKey(dir));
    if (known) {
      setFolder(undefined);
      selectWorkspace(known.key);
    } else setFolder(dir);
  };

  const useManualPath = () => {
    const dir = manualPath.trim();
    if (!dir) return;
    applySelectedDir(dir);
    setPathEntry(false);
  };

  const pickRemoteDir = (dir: string) => {
    setDirPickerOpen(false);
    setPathEntry(false);
    setManualPath("");
    applySelectedDir(dir);
  };

  return {
    folder,
    setFolder,
    pathEntry,
    setPathEntry,
    dirPickerOpen,
    setDirPickerOpen,
    manualPath,
    setManualPath,
    applySelectedDir,
    useManualPath,
    pickRemoteDir,
  };
}
