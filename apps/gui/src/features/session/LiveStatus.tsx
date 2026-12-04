import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { QueuedReason } from "@bindings/QueuedReason";
import type { MessageReceipt } from "@bindings/MessageReceipt";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { useDelivery } from "../../state/activityDelivery";
import { agentModel } from "../../lib/brands";
import { reasonText } from "../../lib/delivery";
import { displayName } from "../../lib/text";
import { goesByName } from "../../lib/workGroup";
import { PersonMessage } from "./SessionMessage";
import { turnStopNote } from "./model";
import { SessionError } from "./TimelineNotice";
import { MessageTimestamp } from "./MessageTimestamp";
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
        <SessionError
          message={message.errorRaw ?? message.error}
          summary={message.error}
          prefix={message.outcomeUnknown ? undefined : "没发出去："}
        >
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
        </SessionError>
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
  turn: MessageReceipt;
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
      {error && <SessionError message={error} />}
    </div>
  );
}

/** Why a turn stopped, and the completion time when it has a visible result. */
export function TurnFoot({ turn, timestampInReply, queued }: { turn: TranscriptTurn; timestampInReply: boolean; queued: boolean }) {
  const note = turnStopNote(turn);
  const visibleResult = !!note || turn.items.some((item) =>
    item.type !== "steer" && (item.type !== "output" || item.text.trim().length > 0),
  );
  const processed = queued && turn.stop_reason === "end_turn" && !visibleResult;
  const stamp = turn.completed_at && (visibleResult || processed) && !timestampInReply
    ? <MessageTimestamp at={turn.completed_at} kind="completed" />
    : null;
  if (processed) return <div className="turn-note" role="status">已处理 {stamp}</div>;
  if (!note) return stamp;
  return (
    <div className={`turn-note ${note.danger ? "danger" : ""}`} title={note.title}>
      <span>{note.text}</span>
      {stamp}
    </div>
  );
}
