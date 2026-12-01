// The top of the list: the connection status pill, new-conversation button, the search, and
// (only when there are remote machines) a filter by machine.
import { Search, Settings, SquarePen, X } from "lucide-react";
import type { RefObject } from "react";
import type { Tone } from "../../lib/connection";
import { Dot } from "../../ui/Dot";
import { IconButton } from "../../ui/IconButton";
import { BrandMark } from "../../ui/Marks";
import type { Status } from "../../ui/Status";
import type { MachineOption } from "./model";
import styles from "./ListHeader.module.css";

const TONE_DOT: Record<Tone, Status> = { ok: "ok", warn: "wait", danger: "bad", muted: "idle" };

export type ListHeaderProps = {
  query: string;
  onQuery: (query: string) => void;
  machines: MachineOption[] | null;
  machine: string;
  onMachine: (key: string) => void;
  connection: { label: string; tone: Tone; title: string };
  onConnection: () => void;
  onNew: () => void;
  onSettings: () => void;
  settingsOn: boolean;
  searchRef: RefObject<HTMLInputElement | null>;
};

export function ListHeader({ query, onQuery, machines, machine, onMachine, connection, onConnection, onNew, onSettings, settingsOn, searchRef }: ListHeaderProps) {
  return (
    <>
      <div className={styles.head}>
        <span className={styles.brand}>
          <BrandMark size={18} />
          <span className={styles.brandName}>CrossAgents</span>
        </span>
        <button
          type="button"
          className={`${styles.connPill} ${styles[connection.tone]}`}
          onClick={onConnection}
          title={connection.title}
          aria-label={`连接状态：${connection.label}，点击打开连接设置`}
        >
          <Dot status={TONE_DOT[connection.tone]} label={connection.label} />
          <span className={styles.connLabel}>{connection.label}</span>
        </button>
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
