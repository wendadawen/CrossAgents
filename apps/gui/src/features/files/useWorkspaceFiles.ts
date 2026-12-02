import { useEffect, useState } from "react";
import { api, errorText, scopePath } from "../../api";
import { resolvePath } from "../../state/fileResolve";
import { parentDirs, type DirState, type FileScope, type FileState } from "./model";

export function useWorkspaceFiles(
  scope: FileScope,
  opts: {
    initialShowAll?: boolean;
    initialOpen?: Set<string>;
    initialLine?: number;
    activePath: string | null;
    contentNonce?: number;
  },
) {
  const [showAll, setShowAll] = useState(opts.initialShowAll ?? true);
  const [dirs, setDirs] = useState<Map<string, DirState>>(new Map());
  const [open, setOpen] = useState<Set<string>>(opts.initialOpen ?? new Set([""]));
  const [root, setRoot] = useState("");
  const [line, setLine] = useState<number | undefined>(opts.initialLine);
  const [file, setFile] = useState<FileState>(null);
  const [reloads, setReloads] = useState(0);

  const loadDir = (dir: string, all = showAll) => {
    setDirs((m) => new Map(m).set(dir, m.get(dir) && m.get(dir) !== "loading" ? m.get(dir)! : "loading"));
    api.filesTree(scope, dir, all).then(
      (r) => {
        if (dir === "") setRoot(r.root);
        setDirs((m) => new Map(m).set(dir, r.entries));
      },
      (e) => setDirs((m) => new Map(m).set(dir, { error: errorText(e) })),
    );
  };

  useEffect(() => {
    setDirs(new Map());
    for (const d of open) loadDir(d, showAll);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [showAll, reloads]);

  useEffect(() => {
    if (!opts.activePath) {
      setFile(null);
      return;
    }
    let live = true;
    setFile("loading");
    api.filesContent(scope, opts.activePath).then(
      (r) => live && setFile(r),
      (e) => live && setFile({ error: errorText(e) }),
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [opts.activePath, reloads, opts.contentNonce]);

  const toggle = (dir: string) => {
    setOpen((s) => {
      const next = new Set(s);
      if (next.has(dir)) next.delete(dir);
      else {
        next.add(dir);
        if (!dirs.has(dir)) loadDir(dir);
      }
      return next;
    });
  };

  const revealParents = (relPath: string) => {
    const ups = parentDirs(relPath);
    setOpen((s) => new Set([...s, "", ...ups]));
    for (const d of ups) if (!dirs.has(d)) loadDir(d);
  };

  const openExternal = (path: string, appId: string | undefined, onCopyNotice: (copied: boolean) => void) => {
    window.crossagents
      ?.openPath?.(scopePath(scope), path, appId, line)
      .then(({ copy }) => onCopyNotice(copy))
      .catch((e) => setFile({ error: errorText(e) }));
  };

  const reload = () => setReloads((n) => n + 1);

  return {
    showAll,
    setShowAll,
    dirs,
    open,
    root,
    line,
    setLine,
    file,
    setFile,
    reloads,
    reload,
    loadDir,
    toggle,
    revealParents,
    openExternal,
    resolvePath: (targetPath: string) => resolvePath(scope, targetPath),
  };
}
