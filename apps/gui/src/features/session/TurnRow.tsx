import { memo, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { TurnFiles } from "../../attach";
import { Avatar, useSpeakerName } from "../../components";
import { answerOf, type AnsweredQuestion } from "../../lib/conversation";
import { full as time } from "../../lib/time";
import { workGroups } from "../../lib/workGroups";
import { PeerMessage } from "../../PeerMessage";
import { Bubble, PersonMessage, fromPerson } from "../../views/SessionMessage";
import { TurnEnded } from "../../views/SessionSteer";
import { LiveLine, TurnChanges, TurnFoot, WaitingTurn } from "./LiveStatus";
import { Steps } from "./ToolSteps";
import { TurnItem } from "./TurnItem";
import { ShownLive } from "./sessionContext";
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
  const speaker = useSpeakerName(agent);
  const [shownLive, setShownLive] = useState<string | null>(null);
  const blocks = workGroups(turn.items);
  const answered = answerOf(turn.from);
  return (
    <div className="turn" data-turn={turn.message_id}>
      {fromPerson(turn) ? (
        <>
          <PersonMessage>
            {(turn.input || !turn.attachments?.length) && <Bubble turn={turn} tree={tree} />}
            <TurnFiles agent={agent.id} files={turn.attachments ?? []} />
          </PersonMessage>
          {!turn.started_at &&
            (turn.withdrawn ? (
              <div className="muted small">已撤回</div>
            ) : (
              <WaitingTurn turn={turn} onSendNow={onSendNow} onWithdraw={onWithdraw} />
            ))}
        </>
      ) : answered ? (
        <AnswerNote answer={answered} at={turn.sent_at} />
      ) : (
        <PeerMessage turn={turn} agents={agents} tree={tree} />
      )}
      {turn.items.length > 0 && (
        <div className={`author ca-chat-by ${styles.chatBy}`} title={time(turn.started_at ?? turn.sent_at)}>
          <Avatar agent={agent} size={22} />
          <span className="who">{speaker}</span>
        </div>
      )}
      <TurnEnded.Provider value={!!turn.completed_at}>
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
              <TurnItem key={i} item={block.item} />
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
      </TurnEnded.Provider>
      {turn.completed_at && <TurnFoot turn={turn} />}
      {turn.completed_at && turn.diff && <TurnChanges turn={turn} agent={agent} />}
    </div>
  );
});
