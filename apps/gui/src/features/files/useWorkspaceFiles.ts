import { useCallback, useEffect, useRef, useState } from "react";
import { api, errorText, scopePath } from "../../api";
import { openExternalPath } from "../../platform/desktop";
import { resolvePath } from "../../state/fileResolve";
import { createKeyedSeqGuard } from "./helpers";
import { parentDirs, scopeKey, type DirState, type FileScope, type FileState } from "./model";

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
  const scopeId = scopeKey(scope);
  const [showAll, setShowAll] = useState(opts.initialShowAll ?? true);
  const [dirs, setDirs] = useState<Map<string, DirState>>(new Map());
  const [open, setOpen] = useState<Set<string>>(opts.initialOpen ?? new Set([""]));
  const [root, setRoot] = useState("");
  const [line, setLine] = useState<number | undefined>(opts.initialLine);
  const [file, setFile] = useState<FileState>(null);
  const [reloads, setReloads] = useState(0);
  const dirGuardRef = useRef(createKeyedSeqGuard());
  const fileSeqRef = useRef(0);
  const openRef = useRef(open);
  openRef.current = open;

  const loadDir = useCallback(
    (dir: string, all = showAll) => {
      const token = dirGuardRef.current.next(dir);
      setDirs((m) => new Map(m).set(dir, m.get(dir) && m.get(dir) !== "loading" ? m.get(dir)! : "loading"));
      api.filesTree(scope, dir, all).then(
        (r) => {
          if (!dirGuardRef.current.isCurrent(token, dir)) return;
          if (dir === "") setRoot(r.root);
          setDirs((m) => new Map(m).set(dir, r.entries));
        },
        (e) => {
          if (!dirGuardRef.current.isCurrent(token, dir)) return;
          setDirs((m) => new Map(m).set(dir, { error: errorText(e) }));
        },
      );
    },
    // `scopeId` uniquely captures `scope` identity without re-running on fresh object literals.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [scopeId, showAll],
  );

  useEffect(() => {
    dirGuardRef.current.resetEpoch();
    setDirs(new Map());
    setRoot("");
    for (const d of openRef.current) loadDir(d, showAll);
  }, [loadDir, reloads, showAll]);

  useEffect(() => {
    const seq = ++fileSeqRef.current;
    if (!opts.activePath) {
      setFile(null);
      return;
    }
    let live = true;
    setFile("loading");
    api.filesContent(scope, opts.activePath).then(
      (r) => {
        if (live && fileSeqRef.current === seq) setFile(r);
      },
      (e) => {
        if (live && fileSeqRef.current === seq) setFile({ error: errorText(e) });
      },
    );
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scopeId, opts.activePath, reloads, opts.contentNonce]);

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
    openExternalPath(scopePath(scope), path, appId, line)
      ?.then(({ copy }) => onCopyNotice(copy))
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
