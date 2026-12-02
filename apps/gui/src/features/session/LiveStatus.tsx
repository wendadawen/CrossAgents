import { useEffect, useLayoutEffect, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { QueuedReason } from "@bindings/QueuedReason";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { useDelivery, usePulse } from "../../activity";
import { useSpeakerName } from "../../components";
import { reasonText } from "../../lib/delivery";
import { QUIET_AFTER, duration, liveActivity, liveNow, quietSeconds } from "../../lib/workGroups";
import { LiveExtras, quietBaseline } from "../../liveTurn";
import { openTool } from "../../panes";
import { PersonMessage } from "../../views/SessionMessage";
import { turnStopNote } from "./model";
import { useLiveLineContexts } from "./sessionContext";
import styles from "./Session.module.css";

export type OutgoingSummary = {
  key: number;
  text: string;
  attachments?: { name: string }[];
  steered?: boolean;
  queued?: QueuedReason;
  error?: string;
  errorRaw?: string;
  outcomeUnknown?: boolean;
};

/** A message sent from here, while the hub wakes the agent up and takes it (or why it did not). */
export function Sending({
  message,
  agent,
  onRetry,
  onDismiss,
}: {
  message: OutgoingSummary;
  agent: Agent;
  onRetry: (key: number) => void;
  onDismiss: (key: number) => void;
}) {
  const delivery = useDelivery(agent.id);
  const speaker = useSpeakerName(agent);
  const state = message.steered
    ? "已插入本轮，等模型读取"
    : message.queued
      ? "排队"
      : delivery?.state === "held"
        ? `等 ${speaker} 自己来取`
        : delivery?.state === "starting" ||
            agent.status === "stopped" ||
            agent.status === "starting" ||
            agent.status === "error"
          ? `正在唤起 ${speaker}…`
          : "发送中…";
  return (
    <div className="turn sending">
      <PersonMessage>
        {(message.text || !message.attachments?.length) && <div className="bubble">{message.text}</div>}
        {!!message.attachments?.length && (
          <div className="turn-note small muted">附件：{message.attachments.map((a) => a.name).join("、")}</div>
        )}
      </PersonMessage>
      {message.error ? (
        <div
          className={`turn-note danger row ${styles.turnNoteEnd}`}
          title={message.errorRaw ?? message.error}
        >
          <span>{message.outcomeUnknown ? message.error : `没发出去：${message.error}`}</span>
          <button
            className="ghost small"
            title="用同一条消息重试，hub 不会重复发送"
            onClick={() => onRetry(message.key)}
          >
            重试
          </button>
          <button className="ghost small" onClick={() => onDismiss(message.key)}>
            删除
          </button>
        </div>
      ) : (
        <div className="working">
          <span className="busy-dots" aria-hidden="true">
            <i />
            <i />
            <i />
          </span>
          <span className="muted small" title={message.queued ? reasonText(message.queued) : undefined}>
            {state}
          </span>
        </div>
      )}
    </div>
  );
}

/** A person's message that has not started yet: waiting with Send Now / Withdraw controls. */
export function WaitingTurn({
  turn,
  onSendNow,
  onWithdraw,
}: {
  turn: TranscriptTurn;
  onSendNow: (messageId: string) => Promise<unknown>;
  onWithdraw: (messageId: string) => Promise<unknown>;
}) {
  const [error, setError] = useState<string>();
  const act = (action: () => Promise<unknown>) => {
    setError(undefined);
    action().catch((err) => setError(err instanceof Error ? err.message : String(err)));
  };
  return (
    <div className={`turn-note row ${styles.turnNoteEnd}`}>
      <span className="v3-st" title={turn.queued_reason ? reasonText(turn.queued_reason) : undefined}>
        排队
      </span>
      <button
        className="ghost small"
        title="打断当前这一轮，先发这条（还是同一条消息）"
        onClick={() => act(() => onSendNow(turn.message_id))}
      >
        立即发送
      </button>
      <button className="ghost small" onClick={() => act(() => onWithdraw(turn.message_id))}>
        撤回
      </button>
      {error && (
        <span className="danger small" title={error}>
          {error}
        </span>
      )}
    </div>
  );
}

/**
 * The bottom of a running turn using server-authored `last_output_at` (with `started_at` / pulse fallback)
 * so switching conversations never resets the elapsed quiet timer.
 */
export function LiveLine({
  agentId,
  since,
  lastOutputAt,
  items,
}: {
  agentId: string;
  since: string;
  lastOutputAt?: string;
  items: TranscriptItem[];
}) {
  const { cwd, follow, info, shown } = useLiveLineContexts();
  const [now, setNow] = useState(Date.now());
  const pulse = usePulse(agentId);
  const seenAt = quietBaseline({ lastOutputAt, since, pulseAt: pulse?.at });
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  useLayoutEffect(() => {
    const el = follow?.el.current;
    if (el && follow?.stick.current && el.scrollHeight - el.scrollTop - el.clientHeight >= 1) {
      el.scrollTop = el.scrollHeight;
    }
  });
  const last = items[items.length - 1];
  const onScreen = last?.type === "tool_call" && shown.id === last.tool_call_id;
  const current = onScreen ? undefined : liveNow(items, cwd);
  const quiet = seenAt !== undefined ? quietSeconds(seenAt, now) : 0;
  return (
    <div className="working live-turn">
      <div className="working-row">
        <span className={`busy-dots ${quiet >= QUIET_AFTER ? "still" : ""}`} aria-hidden="true">
          <i />
          <i />
          <i />
        </span>
        <span className="muted small">{duration(now - new Date(since).getTime())}</span>
        <span>· {liveActivity(items)}</span>
        {info && <LiveExtras agentId={info.agentId} task={info.task} siblings={info.siblings} />}
      </div>
      {current && (
        <div className="working-now" title={current.title}>
          {current.title}
        </div>
      )}
      {current?.output && (
        <pre
          className="working-out"
          aria-label="最新输出"
          title={current.output.hidden ? `前面还有 ${current.output.hidden} 行` : undefined}
        >
          {current.output.lines.join("\n")}
        </pre>
      )}
      {quiet >= QUIET_AFTER && <div className="muted small">已 {quiet} 秒没有新输出</div>}
    </div>
  );
}

/** Under a finished turn only when it did not end normally: why it stopped. */
export function TurnFoot({ turn }: { turn: TranscriptTurn }) {
  const note = turnStopNote(turn);
  if (!note) return null;
  return (
    <div className={`turn-note ${note.danger ? "danger" : ""}`} title={note.title}>
      {note.text}
    </div>
  );
}

export function TurnChanges({ turn, agent }: { turn: TranscriptTurn; agent: Agent }) {
  const files = turn.diff!.files;
  if (!files.length) return null;
  return (
    <button
      type="button"
      className={`v3-link ca-chat-changes ${styles.chatChanges}`}
      onClick={() => openTool("changes", { agent: agent.name, turn: turn.message_id })}
      title={files.map((f) => f.path).join("\n")}
    >
      查看改动
    </button>
  );
}
