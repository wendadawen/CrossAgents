import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { RemoteNodeInfo } from "@bindings/RemoteNodeInfo";
import type { ResumeCommandResponse } from "@bindings/ResumeCommandResponse";
import { ErrorBox, Icon } from "../../components";
import { writeClipboard } from "../../lib/clipboard";
import { isImeEvent } from "../../lib/ime";
import { clock } from "../../lib/time";
import { dismissNotice, useNotices } from "../../notices";
import { OsIcon } from "../../osIcon";
import styles from "./Session.module.css";

/** What the session lost on the way back (src/notices.ts), kept at the top until dismissed. */
export function NoticeBar({ agent }: { agent: Agent }) {
  const notices = useNotices(agent.id);
  if (!notices.length) return null;
  return (
    <div className="notice-bar" role="alert">
      {notices.map((n) => (
        <div key={n.id} className="notice-row">
          <span className="notice-text">{n.message}</span>
          <span className="notice-at">{clock(n.at)}</span>
          <button
            className="ghost icon"
            onClick={() => dismissNotice(agent.id, n.id)}
            title="知道了，关掉这条提示"
            aria-label="关掉这条提示"
          >
            <Icon name="close" size={13} />
          </button>
        </div>
      ))}
    </div>
  );
}

/** Remote node pill shown in the conversation header when the agent runs off the centre hub. */
export function RemoteNodeChip({
  nodeId,
  node,
  os,
}: {
  nodeId: string;
  node?: RemoteNodeInfo;
  os?: "mac" | "macos" | "linux" | "windows";
}) {
  const iconOs = os === "macos" ? "mac" : os;
  return (
    <a
      href="#/settings/devices"
      className={`chip node-chip hide-narrow ${node && !node.online ? "dim" : ""}`}
      title={
        node
          ? `运行在节点 ${node.name}（${node.hostname}，${node.online ? "在线" : "离线"}）`
          : `运行在远程节点 ${nodeId}`
      }
    >
      <OsIcon os={iconOs} size={12} />
      <span>{node?.name ?? nodeId}</span>
      <span className={`dot ${node?.online ? "ok" : "off"}`} aria-hidden="true" />
    </a>
  );
}

/** The command that carries this session on in its own CLI, in a terminal, by the same session id. */
export function ResumePanel({
  data,
  error,
  onClose,
}: {
  data?: ResumeCommandResponse | null;
  error?: string;
  onClose: () => void;
}) {
  const [copied, setCopied] = useState(false);
  const r = data;
  async function copy() {
    if (!r?.command) return;
    try {
      await writeClipboard(r.command);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      // The command is shown; it can be copied by hand.
    }
  }
  return (
    <div className="resume-pop">
      <div className="resume-head">
        <strong>在终端里接着聊</strong>
        <span className="muted small">
          用同一个 session id 恢复原生 CLI 会话{r?.shell === "powershell" ? "，PowerShell 写法" : ""}
        </span>
        <span className="spacer" />
        <button className="ghost icon" onClick={onClose} title="收起" aria-label="收起">
          <Icon name="close" size={14} />
        </button>
      </div>
      {error && <ErrorBox error={error} />}
      {!r ? (
        !error && <p className="muted small">读取中…</p>
      ) : (
        <>
          {r.command ? <pre className="resume-command">{r.command}</pre> : <p className="resume-why">{r.unavailable}</p>}
          <div className="resume-actions">
            <button
              className="small"
              disabled={!r.command}
              onClick={() => void copy()}
              title={r.unavailable ?? "复制到剪贴板，粘贴到终端运行"}
            >
              <span className={`row ${styles.resumeBtnRow}`}>
                <Icon name={copied ? "check" : "copy"} size={13} />
                {copied ? "已复制" : "复制原生恢复命令"}
              </span>
            </button>
            {r.session_id && <span className="muted small mono">session {r.session_id}</span>}
          </div>
          {r.command && r.env.length > 0 && (
            <p className="muted small">
              带上的环境：{r.env.map((e) => e.name).join("、")}。只有账号配置目录和代理，不含令牌。
            </p>
          )}
          {r.notes.map((n) => (
            <p key={n} className="resume-note">
              {n}
            </p>
          ))}
        </>
      )}
    </div>
  );
}

/** The agent's name; click to rename. */
export function AgentName({
  agent,
  small = false,
  onRename,
}: {
  agent: Agent;
  small?: boolean;
  onRename: (name: string) => Promise<unknown>;
}) {
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState(agent.name);
  const [error, setError] = useState<string>();
  async function save() {
    const name = value.trim();
    if (!name || name === agent.name) return setEditing(false);
    try {
      await onRename(name);
      setEditing(false);
      setError(undefined);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }
  if (editing) {
    return (
      <input
        className={`name-edit ${error ? "bad" : ""}`}
        autoFocus
        value={value}
        maxLength={32}
        title={error ?? "Enter 保存 · Esc 取消"}
        aria-label="新名字"
        onChange={(e) => setValue(e.target.value)}
        onBlur={() => void save()}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !isImeEvent(e)) void save();
          if (e.key === "Escape" && !isImeEvent(e)) {
            setEditing(false);
            setError(undefined);
          }
        }}
      />
    );
  }
  const generated = agent.name_source === "generated";
  return (
    <button
      className={small ? "ca-chat-name name-button" : "title name-button"}
      onClick={() => {
        setValue(agent.name);
        setEditing(true);
      }}
      title={generated ? "名字是自动起的，点一下改名" : "点一下改名"}
    >
      {agent.name}
    </button>
  );
}
