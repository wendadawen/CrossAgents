import { memo, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { TurnFiles } from "../../attach";
import { Avatar, Icon, OneLine, beyondFirstLine, firstLine, time, useSpeakerName } from "../../components";
import { answerOf, type AnsweredQuestion } from "../../lib/conversation";
import { isModerationError } from "../../lib/moderation";
import { actionOf, workGroups } from "../../lib/workGroups";
import { openTool } from "../../panes";
import { PeerMessage } from "../../parts";
import { AgentText, Bubble, PersonMessage, fromPerson } from "../../views/SessionMessage";
import { SteerItem, TurnEnded } from "../../views/SessionSteer";
import { LiveLine, TurnFoot, WaitingTurn } from "./LiveStatus";
import { ActionCard, Steps } from "./ToolSteps";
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

function TurnItem({ item }: { item: TranscriptItem }) {
  const action = actionOf(item);
  if (action && item.type === "tool_call") return <ActionCard action={action} call={item} />;
  switch (item.type) {
    case "output":
      return <AgentText text={item.text} />;
    case "error":
      if (isModerationError(item.message)) {
        return (
          <OneLine tone="warn" icon={<Icon name="info" size={13} />} title="上下文已被污染" summary={firstLine(item.message)}>
            <div className="moderation-why-text">
              <p>
                网关的内容审查拦下了这一轮：它扫的是整段上下文，不只是你最后那句话。触发的内容还在历史里，原样重试只会再烧一次
                token。
              </p>
              <p>可以新开一个会话，或先把历史压缩成摘要再继续；仍然要发也可以，只是很可能再被拒一次。</p>
              <pre className="moderation-raw">{item.message}</pre>
            </div>
          </OneLine>
        );
      }
      return (
        <OneLine tone="danger" icon={<Icon name="close" size={13} />} title="报错" summary={firstLine(item.message)}>
          {beyondFirstLine(item.message)}
        </OneLine>
      );
    case "warning":
      return (
        <OneLine tone="warn" icon={<Icon name="info" size={13} />} title="警告" summary={firstLine(item.message)}>
          {beyondFirstLine(item.message)}
        </OneLine>
      );
    default:
      return <SteerItem item={item} />;
  }
}

function TurnChanges({ turn, agent }: { turn: TranscriptTurn; agent: Agent }) {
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
          {!turn.started_at && <WaitingTurn turn={turn} onSendNow={onSendNow} onWithdraw={onWithdraw} />}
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
