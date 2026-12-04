// A reminder over the composer after the gateway's content moderation refused a whole turn.
// It never blocks sending: the same context is still there, so the person decides whether to
// start a new chat, compact the history, or carry on anyway.

import { useEffect, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { Icon, InfoTip } from "../../ui";
import { useCompact } from "./useCompact";
import { homeOf, isChat, wsKey } from "../../lib/projectView";
import s from "./SessionModeration.module.css";

/** Where 新开会话 goes: the same entry the sidebar's 新会话 uses, in this session's workspace. */
const newChatWorkspace = (agent: Agent) => (isChat(agent) ? "" : wsKey(homeOf(agent)));

/** A fresh turn shows the reminder again, even if the last one was dismissed. */
export function SessionModeration({ agent, turn, onCarryOn, onNewChat }: { agent: Agent; turn: TranscriptTurn; onCarryOn?: () => void; onNewChat?: (wsKey: string) => void }) {
  const [dismissed, setDismissed] = useState(false);
  const compact = useCompact(agent);
  useEffect(() => setDismissed(false), [turn.message_id]);
  if (dismissed) return null;

  const carryOn = () => {
    setDismissed(true);
    // The composer is untouched and still enabled; put the cursor where the person sends.
    if (onCarryOn) onCarryOn();
    else document.querySelector<HTMLTextAreaElement>(".dock .composer textarea")?.focus();
  };

  return (
    <div className={s.bar} role="alert">
      <div className={s.head}>
        <strong>内容审查拦截</strong>
        <InfoTip text="审查涉及整段上下文。触发内容仍在历史中，原样重试可能再次被拦截。" />
        <span className="spacer" />
        <button className="ghost icon" onClick={carryOn} title="继续会话" aria-label="收起提示，继续会话">
          <Icon name="close" size={13} />
        </button>
      </div>
      <div className={s.actions}>
        <a className="button small" href="#/new" onClick={() => onNewChat?.(newChatWorkspace(agent))}>
          新开会话
        </a>
        <button
          className="small"
          disabled={compact.busy || !!compact.blocked}
          onClick={() => void compact.compact()}
          title={compact.blocked ?? "让 agent 把历史压缩成摘要，腾出上下文"}
        >
          {compact.busy ? "压缩中…" : "压缩上下文"}
        </button>
        {!compact.busy && compact.blocked && <InfoTip text={compact.blocked} />}
      </div>
      {compact.error && (
        <p className={s.error} role="alert">
          {compact.error}
        </p>
      )}
    </div>
  );
}
