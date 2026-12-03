import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { QueuedReason } from "@bindings/QueuedReason";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { useDelivery } from "../../state/activity";
import { agentModel } from "../../lib/brands";
import { reasonText } from "../../lib/delivery";
import { displayName } from "../../lib/text";
import { goesByName } from "../../lib/workGroup";
import { openTool } from "../../state/panes";
import { PersonMessage } from "./SessionMessage";
import { turnStopNote } from "./model";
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
  members,
  onRetry,
  onDismiss,
}: {
  message: OutgoingSummary;
  agent: Agent;
  members?: Set<string>;
  onRetry: (key: number) => void;
  onDismiss: (key: number) => void;
}) {
  const delivery = useDelivery(agent.id);
  const speaker = goesByName(agent, members ?? new Set()) ? displayName(agent) : agentModel(agent);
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
          <span className={styles.busyDots} aria-hidden="true">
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
        title="中断当前执行并立即发送"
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
      onClick={() => openTool("changes", { agent: agent.id, turn: turn.message_id })}
      title={files.map((f) => f.path).join("\n")}
    >
      查看改动
    </button>
  );
}
