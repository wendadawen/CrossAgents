import { useState } from "react";
import type { WorkspaceOption } from "./model";

export function useHomePath(input: {
  list: readonly WorkspaceOption[];
  wsKey: (path: string) => string;
  selectWorkspace: (key: string) => void;
}) {
  const [folder, setFolder] = useState<string>();
  const [pathEntry, setPathEntry] = useState(false);
  const [dirPickerOpen, setDirPickerOpen] = useState(false);
  const [manualPath, setManualPath] = useState("");

  const applySelectedDir = (dir: string) => {
    const known = input.list.find((w) => w.key === input.wsKey(dir));
    if (known) {
      setFolder(undefined);
      input.selectWorkspace(known.key);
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

  const resetPathForNode = () => {
    setFolder(undefined);
    input.selectWorkspace("");
    setPathEntry(false);
    setDirPickerOpen(false);
    setManualPath("");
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
    resetPathForNode,
  };
}
