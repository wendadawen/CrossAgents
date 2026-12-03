import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { ResumeCommandResponse } from "@bindings/ResumeCommandResponse";
import { ErrorBox, Icon } from "../../ui";
import { writeClipboard } from "../../lib/clipboard";
import { WorkTitleEditor } from "../../lib/WorkTitleEditor";
import styles from "./Session.module.css";
import resumeStyles from "./SessionResume.module.css";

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
    <div className={resumeStyles.resumePop}>
      <div className={resumeStyles.resumeHead}>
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
          {r.command ? <pre className={resumeStyles.resumeCommand}>{r.command}</pre> : <p className={resumeStyles.resumeWhy}>{r.unavailable}</p>}
          <div className={resumeStyles.resumeActions}>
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
            <p key={n} className={resumeStyles.resumeNote}>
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
  if (editing) {
    return (
      <WorkTitleEditor
        value={agent.name}
        placement={small ? "secondary" : "primary"}
        maxLength={32}
        label="新名字"
        onCancel={() => setEditing(false)}
        onSave={async (name) => {
          await onRename(name);
          setEditing(false);
        }}
      />
    );
  }
  const generated = agent.name_source === "generated";
  return (
    <button
      type="button"
      className={small ? "ca-chat-name name-button" : "title name-button"}
      onClick={() => setEditing(true)}
      title={generated ? "名字是自动起的，点一下改名" : "点一下改名"}
    >
      {agent.name}
    </button>
  );
}
