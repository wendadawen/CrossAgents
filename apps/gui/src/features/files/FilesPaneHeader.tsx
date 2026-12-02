import { ChevronLeft, Maximize2, RefreshCw, X } from "lucide-react";
import { baseOf } from "../../lib/files";
import { DisplayControls } from "./CodePreview";
import fs from "./Files.module.css";
import { splitFilePath } from "./helpers";
import { OpenWithMenu } from "./OpenWithMenu";

/** The files open in the pane, with a close button each. */
export function FileTabs({
  tabs,
  active,
  onPick,
  onClose,
  narrow,
  onBack,
}: {
  tabs: string[];
  active: string | null;
  onPick: (path: string) => void;
  onClose: (path: string) => void;
  narrow: boolean;
  onBack: () => void;
}) {
  if (!tabs.length) return null;
  return (
    <div className={fs.fpTabs}>
      {narrow && (
        <button className={`ghost icon ${fs.fpBack}`} onClick={onBack} title="回到文件列表" aria-label="回到文件列表">
          <ChevronLeft size={15} />
        </button>
      )}
      <div className={fs.fpTabScroll} role="tablist" aria-label="打开的文件">
        {tabs.map((path) => (
          <span key={path} className={`${fs.fpTab} ${path === active ? fs.on : ""}`}>
            <button role="tab" aria-selected={path === active} className={fs.fpTabPick} onClick={() => onPick(path)} title={path}>
              <span className={fs.fpTabName}>{baseOf(path)}</span>
            </button>
            <button className={fs.fpTabX} onClick={() => onClose(path)} title={`关闭 ${baseOf(path)}`} aria-label={`关闭 ${baseOf(path)}`}>
              <X size={12} />
            </button>
          </span>
        ))}
      </div>
    </div>
  );
}

/** Path, preview/source and outline switch, and the way back to the big viewer. */
export function FileCrumbs({
  path,
  line,
  title,
  markdown,
  source,
  onSource,
  outline,
  onOutline,
  canOutline,
  onZoom,
  onReload,
  canOpen,
  onOpen,
}: {
  path: string;
  line?: number;
  title?: string;
  markdown: boolean;
  source: boolean;
  onSource: (value: boolean) => void;
  outline: boolean;
  onOutline: (value: boolean) => void;
  canOutline: boolean;
  onZoom: () => void;
  onReload: () => void;
  canOpen: boolean;
  onOpen: (path: string, appId?: string) => void;
}) {
  const parts = splitFilePath(path);
  return (
    <div className={fs.fpCrumbs}>
      <nav className={fs.fpCrumb} title={title ?? path} aria-label="文件路径">
        {parts.map((part, i) => (
          <span key={i}>
            <span className={i === parts.length - 1 ? "leaf" : ""}>{part}</span>
            {i < parts.length - 1 && <span className="sep">/</span>}
          </span>
        ))}
        {line && <span className={fs.fpLineTag}>第 {line} 行</span>}
      </nav>
      <div className={fs.fpCrumbActions}>
        {markdown && (
          <DisplayControls
            source={source}
            onSource={onSource}
            outline={outline}
            onOutline={onOutline}
            canOutline={canOutline}
          />
        )}
        <button className="ghost icon" onClick={onReload} title="重新读取" aria-label="重新读取">
          <RefreshCw size={13} />
        </button>
        {canOpen && <OpenWithMenu compact onOpen={(appId) => onOpen(path, appId)} />}
        <button className="ghost icon" onClick={onZoom} title="在中间弹窗打开当前文件和行" aria-label="放大">
          <Maximize2 size={14} />
        </button>
      </div>
    </div>
  );
}
