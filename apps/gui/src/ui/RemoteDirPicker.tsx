// Unified directory browser implemented with AdaptiveSheet (centered dialog on wide screens,
// rounded bottom sheet on narrow screens) with clickable path breadcrumbs and folder filtering.

import { useEffect, useMemo, useState, type FormEvent, type RefObject } from "react";
import { ArrowUp, Edit3, Folder, Home, RefreshCw } from "lucide-react";
import type { ListDirsResponse } from "@bindings/ListDirsResponse";
import { errorText } from "../lib/apiClient";
import { listDirs } from "../lib/remoteDirs";
import { usePlatform } from "../platform";
import { AdaptiveSheet } from "./AdaptiveSheet";
import { ErrorBox } from "./Badges";
import { OsIcon } from "./OsIcon";
import s from "./RemoteDirPicker.module.css";

function normalizeOs(os?: string | null): "macos" | "linux" | "windows" | undefined {
  const v = os?.trim().toLowerCase();
  if (v === "macos" || v === "darwin" || v === "mac") return "macos";
  if (v === "linux") return "linux";
  if (v === "windows" || v === "win32") return "windows";
  return undefined;
}

type Crumb = { label: string; path: string };

function buildBreadcrumbs(rawPath: string): Crumb[] {
  const clean = rawPath.trim();
  if (!clean) return [];
  const isWin = clean.includes("\\") || /^[A-Za-z]:/.test(clean);
  if (isWin) {
    const normalized = clean.replace(/\//g, "\\").replace(/\\+$/, "");
    const parts = normalized.split("\\").filter(Boolean);
    return parts.map((seg, idx) => ({
      label: idx === 0 && !seg.endsWith("\\") ? `${seg}\\` : seg,
      path: idx === 0 ? `${parts[0]}\\` : parts.slice(0, idx + 1).join("\\"),
    }));
  }
  const parts = clean.split("/").filter(Boolean);
  return [
    { label: "/", path: "/" },
    ...parts.map((seg, idx) => ({
      label: seg,
      path: "/" + parts.slice(0, idx + 1).join("/"),
    })),
  ];
}

export function RemoteDirPicker({
  label,
  os,
  initialPath = "",
  returnFocusRef,
  onSelect,
  onClose,
}: {
  label: string;
  os?: string;
  initialPath?: string;
  returnFocusRef?: RefObject<HTMLElement | null>;
  onSelect: (path: string) => void;
  onClose: () => void;
}) {
  const { input } = usePlatform();
  const [data, setData] = useState<ListDirsResponse>();
  const [pathInput, setPathInput] = useState(initialPath);
  const [editingPath, setEditingPath] = useState(false);
  const [filter, setFilter] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string>();

  const load = (targetPath: string) => {
    setLoading(true);
    setError(undefined);
    listDirs(targetPath || undefined).then(
      (res) => {
        setData(res);
        setPathInput(res.path);
        setFilter("");
        setEditingPath(false);
        setLoading(false);
      },
      (err) => {
        setError(errorText(err));
        setLoading(false);
      },
    );
  };

  useEffect(() => {
    load(initialPath);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const visibleDirs = useMemo(() => {
    const dirs = data?.dirs ?? [];
    const q = filter.trim().toLowerCase();
    if (!q) return dirs;
    return dirs.filter((d) => d.name.toLowerCase().includes(q));
  }, [data, filter]);

  const jump = (e: FormEvent) => {
    e.preventDefault();
    load(pathInput.trim());
  };

  const resolvedOs = normalizeOs(data?.os ?? os);
  const canPick = !!data?.path;
  const crumbs = useMemo(() => buildBreadcrumbs(data?.path ?? ""), [data?.path]);

  return (
    <AdaptiveSheet
      open
      onClose={onClose}
      returnFocusRef={returnFocusRef}
      className={s.dirPicker}
      title={
        <>
          <OsIcon os={resolvedOs} size={15} />
          <span className="truncate">选择 {label} 上的目录</span>
        </>
      }
      footer={
        <>
          <span className={`${s.dirPickerCurrent} mono`} title={data?.path || pathInput}>
            {data?.path || "请选择目录"}
          </span>
          <div className="row">
            <button type="button" className="ghost small" onClick={onClose}>
              取消
            </button>
            <button
              type="button"
              className="primary small"
              disabled={!canPick || loading}
              onClick={() => data?.path && onSelect(data.path)}
            >
              选择此目录
            </button>
          </div>
        </>
      }
    >
      <div className={`${s.caDirCrumbs} ca-dir-crumbs`} aria-label="当前路径导航">
        <button
          type="button"
          className={s.caDirCrumb}
          onClick={() => load("")}
          disabled={loading}
          title="回到主目录"
          aria-label="回到主目录"
        >
          <Home size={13} />
        </button>
        {data?.parent && (
          <button
            type="button"
            className={s.caDirCrumb}
            onClick={() => load(data.parent!)}
            disabled={loading}
            title="上一级目录"
            aria-label="上一级目录"
          >
            <ArrowUp size={13} />
          </button>
        )}
        {crumbs.map((c, idx) => (
          <button
            key={c.path}
            type="button"
            className={`${s.caDirCrumb} mono ${idx === crumbs.length - 1 ? s.active : ""}`}
            onClick={() => load(c.path)}
            disabled={loading}
          >
            {c.label}
          </button>
        ))}
      </div>

      {editingPath ? (
        <form className={s.caDirToolbar} onSubmit={jump}>
          <input
            className="mono"
            value={pathInput}
            onChange={(e) => setPathInput(e.target.value)}
            placeholder={resolvedOs === "windows" ? "例如 C:\\Users\\..." : "例如 /Users/..."}
            aria-label="输入完整目录路径"
            autoFocus={input !== "touch"}
          />
          <button type="submit" className="primary small" disabled={loading}>
            前往
          </button>
          <button type="button" className="ghost small" onClick={() => setEditingPath(false)}>
            取消
          </button>
        </form>
      ) : (
        <div className={s.caDirToolbar}>
          <input
            type="search"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder="筛选当前目录下的文件夹…"
            aria-label="筛选文件夹"
          />
          <button
            type="button"
            className="ghost icon small"
            onClick={() => setEditingPath(true)}
            title="手动输入路径"
            aria-label="手动输入路径"
          >
            <Edit3 size={13} />
          </button>
          <button
            type="button"
            className="ghost icon small"
            onClick={() => load(data?.path ?? pathInput)}
            disabled={loading}
            title="刷新"
            aria-label="刷新"
          >
            <RefreshCw size={13} />
          </button>
        </div>
      )}

      {error && (
        <div className={s.dirPickerErr}>
          <ErrorBox error={error} />
        </div>
      )}

      <div className={s.dirPickerList} role="listbox" aria-label="子目录列表">
        {loading && !data ? (
          <div className={s.dirPickerEmpty}>正在读取 {label} 的目录…</div>
        ) : visibleDirs.length === 0 ? (
          <div className={s.dirPickerEmpty}>
            {filter.trim() ? "没有匹配的文件夹" : "这个目录下没有子文件夹"}
          </div>
        ) : (
          visibleDirs.map((dir) => (
            <button
              key={dir.path}
              type="button"
              className={s.dirPickerRow}
              onClick={() => load(dir.path)}
              title={dir.path}
            >
              <Folder size={15} />
              <span className={s.dirPickerName}>{dir.name}</span>
            </button>
          ))
        )}
        {data?.truncated && (
          <div className={`${s.dirPickerEmpty} small`}>
            仅显示前 500 个文件夹，点右侧编辑图标可直接输入完整路径
          </div>
        )}
      </div>
    </AdaptiveSheet>
  );
}
