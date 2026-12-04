import { memo, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { TurnFiles } from "../../ui/Attachments";
import { answerOf, type AnsweredQuestion } from "../../lib/conversation";
import { full as time } from "../../lib/time";
import { workGroups } from "../../lib/workGroups";
import { PeerMessage } from "./PeerMessage";
import { Bubble, PersonMessage, fromPerson } from "./SessionMessage";
import { TurnEnded } from "./SessionSteer";
import { TurnFoot, WaitingTurn } from "./LiveStatus";
import { LiveLine } from "./LiveTurn";
import { Steps } from "./ToolSteps";
import { TurnItem } from "./TurnItem";
import { MessageTimestamp } from "./MessageTimestamp";
import { ShownLive, ToolTurnContext } from "./sessionContext";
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

export const TurnRow = memo(function TurnRow({
  turn,
  agent,
  agents,
  tree,
  onSendNow,
  onWithdraw,
}: {
  turn: TranscriptTurn;
  agent: Agent;
  agents: Agent[];
  tree: RunDetail[];
  onSendNow: (messageId: string) => Promise<unknown>;
  onWithdraw: (messageId: string) => Promise<unknown>;
}) {
  const running = !!turn.started_at && !turn.completed_at;
  const [shownLive, setShownLive] = useState<string | null>(null);
  const blocks = workGroups(turn.items);
  const answered = answerOf(turn.from);
  const last = blocks.at(-1);
  const inlineCompletion =
    turn.completed_at &&
    (!turn.stop_reason || turn.stop_reason === "end_turn") &&
    last?.kind === "item" &&
    last.item.type === "output" &&
    last.item.text.trim().length > 0
      ? turn.completed_at
      : undefined;
  return (
    <div className="turn" data-turn={turn.message_id}>
      {fromPerson(turn) ? (
        <>
          <PersonMessage>
            {(turn.input || !turn.attachments?.length) && <Bubble turn={turn} tree={tree} />}
            <TurnFiles agent={agent.id} files={turn.attachments ?? []} />
            <MessageTimestamp at={turn.sent_at} kind="sent" />
          </PersonMessage>
          {!turn.started_at &&
            (turn.withdrawn ? (
              <div className="muted small">已撤回</div>
            ) : (
              <WaitingTurn turn={turn} onSendNow={onSendNow} onWithdraw={onWithdraw} />
            ))}
        </>
      ) : answered ? (
        <>
          <AnswerNote answer={answered} at={turn.sent_at} />
          <MessageTimestamp at={turn.sent_at} kind="sent" />
        </>
      ) : (
        <PeerMessage turn={turn} agents={agents} tree={tree} />
      )}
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
                since={turn.started_at!}
                lastOutputAt={turn.last_output_at}
                items={turn.items}
              />
            )}
          </ShownLive.Provider>
        </ToolTurnContext.Provider>
      </TurnEnded.Provider>
      {turn.completed_at && <TurnFoot turn={turn} timestampInReply={!!inlineCompletion} />}
    </div>
  );
});
