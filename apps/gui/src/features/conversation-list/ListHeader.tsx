// The top of the list: the active host switcher trigger, new-conversation button, settings, and search.
import { Search, Settings, SquarePen, X } from "lucide-react";
import type { ReactNode, RefObject } from "react";
import { IconButton } from "../../ui/IconButton";
import styles from "./ListHeader.module.css";

export type ListHeaderProps = {
  query: string;
  onQuery: (query: string) => void;
  railExpand?: ReactNode;
  hostControl: ReactNode;
  onNew: () => void;
  onSettings: () => void;
  settingsOn: boolean;
  searchRef: RefObject<HTMLInputElement | null>;
};

export function ListHeader({ query, onQuery, railExpand, hostControl, onNew, onSettings, settingsOn, searchRef }: ListHeaderProps) {
  return (
    <>
      <div className={styles.head}>
        {railExpand}
        {hostControl}
        <IconButton label="新对话" onClick={onNew}>
          <SquarePen size={18} strokeWidth={1.75} />
        </IconButton>
        <IconButton label="设置" pressed={settingsOn} onClick={onSettings}>
          <Settings size={18} strokeWidth={1.75} />
        </IconButton>
      </div>
      <label className={styles.search} data-conv-search>
        <Search size={16} aria-hidden="true" />
        <input
          ref={searchRef}
          type="search"
          value={query}
          onChange={(e) => onQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") onQuery("");
          }}
          placeholder="搜索对话"
          aria-label="搜索对话的标题和内容"
        />
        {query && (
          <button type="button" className={styles.clear} onClick={() => onQuery("")} aria-label="清除搜索">
            <X size={14} />
          </button>
        )}
      </label>
    </>
  );
}
