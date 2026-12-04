import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { MessageReceipt } from "@bindings/MessageReceipt";
import { agentModel } from "../../lib/brands";
import { isKickoff } from "../../lib/messageText";
import { taskQuestionOf } from "../../lib/peerQuestion";
import { taskState } from "../../lib/taskState";
import { displayName, sessionHref } from "../../lib/text";
import { findTask } from "../../lib/runTasks";
import { TurnFiles } from "../../ui/Attachments";
import { StateWord } from "../../ui/StateWord";
import { TaskCard } from "./TaskCard";
import { Avatar } from "../../ui/Avatar";
import { CopyButton } from "../../ui";
import msgStyles from "./SessionMessage.module.css";
import { MessageTimestamp } from "./MessageTimestamp";
import rw from "../../ui/RunWidgets.module.css";

function preview(text: string): string {
  // Skip the "Message from alice:" header agent_send adds; the sender is shown already.
  const line =
    text
      .split("\n")
      .map((l) => l.trim())
      .find((l) => l && !/^Message from .*:$/.test(l)) ?? "";
  return line.length > 120 ? line.slice(0, 120) + "…" : line;
}

/**
 * A message from the orchestrator or another agent, as one collapsible line:
 * `↙ 编排 · #a 已合并  first line ›`, or `↙ 来自 [avatar] Rex  first line ›`. Only a person's own
 * messages are bubbles on the right.
 */
export function PeerMessage({ turn, agents, tree, agentId }: { turn: MessageReceipt; agents: Agent[]; tree?: RunDetail[]; agentId: string }) {
  const [open, setOpen] = useState(false);
  const from = turn.from!;
  const sender = from.kind === "agent" ? agents.find((a) => a.id === from.agent_id) : undefined;
  const found = from.kind === "orchestrator" ? findTask(tree, from.task_id) : undefined;
  const run = from.kind === "orchestrator" ? (found?.run ?? tree?.find((d) => d.run.id === from.run_id)?.run) : undefined;
  // A member's question to the issuer (task_ask): the issuer answers it, the person does not.
  const asked = from.kind === "agent" ? taskQuestionOf(turn.input) : undefined;
  const body = asked ? asked.body : turn.input;
  const askedTask = asked ? findTask(tree, asked.taskId) : undefined;
  const card = found ?? askedTask;

  return (
    <div className={`${rw.peer} ${open ? rw.open : ""}`} data-task-card-message={card?.task.id}>
      <button className={rw.peerLine} onClick={() => setOpen(!open)} aria-expanded={open}>
        <span className={rw.peerArrow} aria-hidden="true">
          ↙
        </span>
        {asked ? (
          <>
            <span className={rw.peerFrom}>
              {sender && <Avatar agent={sender} size={16} />}
              {sender ? displayName(sender) : "另一个 agent"} 问 Leader
            </span>
            <span className={rw.peerTask}>
              · <code>#{asked.key}</code>
              {askedTask && <StateWord state={taskState(askedTask.task, askedTask.tasks, undefined, askedTask.verification)} />}
            </span>
            <span className={msgStyles.peerBadge} title="这是问 Leader 的，你不用回答">
              Leader 处理
            </span>
          </>
        ) : from.kind === "agent" ? (
          <span className={rw.peerFrom}>
            来自 {sender && <Avatar agent={sender} size={16} />}
            {sender ? displayName(sender) : "另一个 agent"}
          </span>
        ) : (
          <span className={rw.peerFrom}>{from.kind === "notice" ? "系统通知" : "编排"}</span>
        )}
        {turn.reply_excerpt && (
          <span className="peer-reply" title="回复的消息">
            ↩ 回复「{turn.reply_excerpt}」
          </span>
        )}
        {found && (
          <span className={rw.peerTask}>
            <code>#{found.task.key}</code>
            <StateWord state={taskState(found.task, found.tasks, undefined, found.verification)} />
          </span>
        )}
        {!found && run && <span className={rw.peerRun}>{run.title}</span>}
        {!open && <span className={rw.peerPreview}>{from.kind === "orchestrator" && isKickoff(turn.input) ? "开始新一轮" : preview(body)}</span>}
        <span className="disclosure" aria-hidden="true">
          {open ? "▾" : "▸"}
        </span>
      </button>
      {open && (
        <div className={`peer-body ${rw.peerBody}`}>
          {card && <TaskCard task={card.task} run={card.run} agents={agents} siblings={card.tasks} verification={card.verification} />}
          <div className={rw.peerText}>{body}</div>
          <TurnFiles agent={agentId} files={turn.attachments ?? []} />
          <MessageTimestamp at={turn.accepted_at} kind="received" />
          <div className="copy-row">
            <CopyButton className="msg-copy" text={body} iconOnly title="复制这条消息的 markdown 原文" />
          </div>
          {sender && (
            <div className="small muted">
              {displayName(sender)} · {agentModel(sender)} · <a href={sessionHref(sender)}>打开</a>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
