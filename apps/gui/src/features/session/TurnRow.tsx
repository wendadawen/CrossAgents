import { memo, useState } from "react";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Transcript } from "@bindings/Transcript";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { MessageReceipt } from "@bindings/MessageReceipt";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { OneLine } from "../../ui";
import { MessageTimestamp } from "./MessageTimestamp";
import { approvalPresentation, linkedApprovalTurn } from "./model";
import { TurnFiles } from "../../ui/Attachments";
import { answerOf, isPerson, type AnsweredQuestion } from "../../lib/conversation";
import { full as time } from "../../lib/time";
import { workGroups } from "../../lib/workGroups";
import { PeerMessage } from "./PeerMessage";
import { Bubble, PersonMessage } from "./SessionMessage";
import { SteerItem, TurnEnded } from "./SessionSteer";
import { TurnFoot, WaitingTurn } from "./LiveStatus";
import { LiveLine } from "./LiveTurn";
import { Steps } from "./ToolSteps";
import { TurnItem } from "./TurnItem";
import { ShownLive, ToolTurnContext } from "./sessionContext";
import sl from "./StreamLayout.module.css";
import styles from "./Session.module.css";

function AnswerNote({ answer, at }: { answer: AnsweredQuestion; at: string }) {
  return (
    <div className={`ca-chat-qa ${styles.qa}`} title={time(at)}>
      <div className={`ca-chat-q ${styles.qaQ}`}>{answer.question}</div>
      <div className={`ca-chat-a ${styles.qaA}`}>你的回答：{answer.answer}</div>
      {answer.defaulted && <div className={`ca-chat-qa-late ${styles.qaLate}`}>回答前已按默认「{answer.defaulted}」继续</div>}
    </div>
  );
}

export function ApprovalRow({ entry, transcript, onJump }: {
  entry: Extract<TimelineEntry, { kind: "approval" }>;
  transcript: Transcript;
  onJump: (id: string) => void;
}) {
  const presentation = approvalPresentation(entry.receipt);
  const linked = linkedApprovalTurn(entry.receipt, entry.link, transcript);
  return (
    <div className="turn" data-entry={String(entry.seq)} data-approval="" data-resolution={entry.receipt.resolution?.kind ?? "pending"} data-delivery={entry.receipt.delivery?.evidence.kind ?? "absent"}>
      <OneLine tone={presentation.tone} title="权限审批" summary={entry.title || undefined} icon={<span aria-hidden="true">◇</span>}>
        {entry.title && <div className="pre small">{entry.title}</div>}
        {presentation.deliveryReason && <div className="small muted">{presentation.deliveryReason}</div>}
        {linked && <button type="button" className="ghost small" onClick={() => onJump(String(linked.seq))}>查看关联工具 ↗</button>}
        <MessageTimestamp at={entry.at} kind="reported" />
      </OneLine>
      <div className="turn-note small" role="status">{presentation.label} · {presentation.delivery}</div>
    </div>
  );
}

/** The accepted input stays at its own persisted position. */
export function ReceiptRow({ receipt, pending, agent, tree, onJump, onSendNow, onWithdraw }: {
  receipt: MessageReceipt;
  pending: boolean;
  agent: Agent;
  tree: RunDetail[];
  onJump: (id: string) => void;
  onSendNow: (messageId: string) => Promise<unknown>;
  onWithdraw: (messageId: string) => Promise<unknown>;
}) {
  const anchor = String(receipt.accepted_seq);
  if (!isPerson(receipt.from)) return <div data-entry={anchor} className={sl.silentEntry} aria-hidden="true" />;
  const answered = answerOf(receipt.from);
  return (
    <div className="turn" data-receipt={receipt.message_id} data-entry={anchor}>
      <PersonMessage sentAt={receipt.accepted_at}>
        {answered ? <AnswerNote answer={answered} at={receipt.accepted_at} /> : <>
          {(receipt.input || !receipt.attachments?.length) && <Bubble turn={receipt} tree={tree} />}
          <TurnFiles agent={agent.id} files={receipt.attachments ?? []} />
        </>}
      </PersonMessage>
      {receipt.withdrawn ? <div className="muted small">已撤回</div> : pending ? (
        <WaitingTurn turn={receipt} onSendNow={onSendNow} onWithdraw={onWithdraw} />
      ) : receipt.execution_seq !== null && receipt.queued_reason ? (
        <div className={`turn-note ${styles.turnNoteEnd}`}>
          <button type="button" className="ghost small" onClick={() => onJump(String(receipt.execution_seq))}>查看处理结果 ↗</button>
        </div>
      ) : null}
    </div>
  );
}

export const TurnRow = memo(function TurnRow({
  turn,
  receipt,
  agent,
  agents,
  tree,
  onJump,
}: {
  turn: TranscriptTurn;
  receipt?: MessageReceipt;
  agent: Agent;
  agents: Agent[];
  tree: RunDetail[];
  onJump: (id: string) => void;
}) {
  const running = !turn.completed_at;
  const [shownLive, setShownLive] = useState<string | null>(null);
  const blocks = workGroups(turn.items);
  const queued = !!receipt?.queued_reason;
  const person = receipt && isPerson(receipt.from);
  const visibleResult = turn.items.some((item) => item.type !== "output" || item.text.trim().length > 0);
  // Immediate empty turns still have their execution anchor without an empty visible card.
  const silent = !running && !queued && (!turn.stop_reason || turn.stop_reason === "end_turn") && !visibleResult;
  const last = blocks.at(-1);
  const inlineCompletion =
    turn.completed_at &&
    (!turn.stop_reason || turn.stop_reason === "end_turn") &&
    last?.kind === "item" &&
    last.item.type === "output" &&
    last.item.text.trim().length > 0
      ? turn.completed_at
      : undefined;
  if (silent && (person || receipt?.from?.kind === "notice")) {
    return <div data-turn={turn.message_id} data-entry={String(turn.seq)} className={sl.silentEntry} aria-hidden="true" />;
  }
  return (
    <div className="turn" data-turn={turn.message_id} data-entry={String(turn.seq)}>
      {receipt && (person ? queued && (
        <div className="turn-note">
          <button type="button" className="ghost small" onClick={() => onJump(String(receipt.accepted_seq))}>↩ 处理排队消息</button>
        </div>
      ) : <PeerMessage turn={receipt} agents={agents} tree={tree} agentId={agent.id} />)}
      <TurnEnded.Provider value={!!turn.completed_at}>
        <ToolTurnContext.Provider value={{ agentId: agent.id, messageId: turn.message_id }}>
          <ShownLive.Provider value={{ id: shownLive, set: setShownLive }}>
            {blocks.map((block, i) =>
              block.kind === "steps" ? (
                <Steps
                  key={i}
                  steps={block.steps}
                  cwd={agent.cwd}
                  live={running && i === blocks.length - 1 ? setShownLive : undefined}
                />
              ) : block.item.type === "steer" ? (
                <SteerItem key={block.item.message_id} item={block.item} agents={agents} />
              ) : (
                <TurnItem
                  key={i}
                  item={block.item}
                  streaming={running && i === blocks.length - 1}
                  completedAt={i === blocks.length - 1 ? inlineCompletion : undefined}
                />
              ),
            )}
            {running && (
              <LiveLine
                agentId={agent.id}
                since={turn.started_at}
                lastOutputAt={turn.last_output_at}
                items={turn.items}
              />
            )}
          </ShownLive.Provider>
        </ToolTurnContext.Provider>
      </TurnEnded.Provider>
      {turn.completed_at && <TurnFoot turn={turn} timestampInReply={!!inlineCompletion} queued={queued} />}
    </div>
  );
});
