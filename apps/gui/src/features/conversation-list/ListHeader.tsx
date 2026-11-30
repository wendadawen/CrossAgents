// The top of the list: the new-conversation button, the search, and (only when there are remote
// machines) a filter by machine.
import { Search, Settings, SquarePen, X } from "lucide-react";
import type { RefObject } from "react";
import { IconButton } from "../../ui/IconButton";
import type { MachineOption } from "./model";
import styles from "./ListHeader.module.css";

export type ListHeaderProps = {
  query: string;
  onQuery: (query: string) => void;
  machines: MachineOption[] | null;
  machine: string;
  onMachine: (key: string) => void;
  onNew: () => void;
  onSettings: () => void;
  settingsOn: boolean;
  searchRef: RefObject<HTMLInputElement | null>;
};

export function ListHeader({ query, onQuery, machines, machine, onMachine, onNew, onSettings, settingsOn, searchRef }: ListHeaderProps) {
  return (
    <>
      <div className={styles.head}>
        <span className={styles.brand}>CrossAgents</span>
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
      {machines && (
        <div className={styles.machines} role="group" aria-label="机器">
          {machines.map((m) => (
            <button key={m.key} type="button" className={styles.machine} aria-pressed={machine === m.key} onClick={() => onMachine(m.key)}>
              {m.label}
            </button>
          ))}
        </div>
      )}
    </>
  );
}
