import type { ReactNode } from "react";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import { activityWord, stClass, type Word } from "../../lib/taskWord";
import type { Agent } from "@bindings/Agent";
import { agentModel, vendorName } from "../../lib/brands";
import { agentStateWord } from "../../lib/conversationMeta";
import { goesByName } from "../../lib/workGroup";
import { Dot } from "../../ui/Dot";
import { AgentName } from "./SessionResume";
import type { HeaderExtras } from "./viewItems";
import styles from "./Session.module.css";

export function SessionHeaderTitle({
  agent,
  driver,
  narrow,
  members,
  extras,
  task,
  delivery,
  waitsForPerson,
  onRenameAgent,
}: {
  agent: Agent;
  driver: string | null;
  narrow: boolean;
  members: Set<string>;
  extras?: HeaderExtras;
  task?: { id: string; key: string; href?: string; word: Word };
  delivery: DeliveryStatus;
  waitsForPerson: boolean;
  onRenameAgent: (name: string) => Promise<unknown>;
}) {
  const own = waitsForPerson ? activityWord("waiting_human") : delivery.state === "turn" || delivery.state === "starting" ? activityWord("working") : agent.status === "error" ? agentStateWord(agent.status) : undefined;
  const state = extras?.state ?? own;
  const titled = !!extras?.title;
  const named = goesByName(agent, members);
  const topic = titled ? undefined : agent.topic?.trim() || (named ? undefined : "新对话");
  const model = agentModel(agent);
  const sub: ReactNode = narrow ? extras?.sub : undefined;
  const group = titled;

  return (
    <>
      <span className={`who-block ca-chat-titles ${styles.chatTitles}`}>
        {titled ? (
          extras!.title
        ) : topic ? (
          <span className="title ca-chat-title" title={topic}>
            {topic}
          </span>
        ) : (
          <AgentName agent={agent} onRename={onRenameAgent} />
        )}
        {sub ?? (
          <span
            className={`ca-chat-who ${styles.chatWho}`}
            title={!group && driver ? `${vendorName(agent.plugin)}，driver ${driver}` : undefined}
          >
            {(topic || titled) && named && <AgentName agent={agent} small onRename={onRenameAgent} />}
            {model && (
              <span className={(topic || titled) && named ? "ca-chat-model" : undefined}>
                {(topic || titled) && named ? "，" : ""}
                {model}
              </span>
            )}
          </span>
        )}
      </span>
      {task ? (
        task.href ? (
          <a
            className={`v3-st ${stClass(task.word.tone)}`}
            role="status"
            href={task.href}
            title={task.word.detail}
            aria-label={`${task.word.word} #${task.key}`}
          >
            {task.word.tone === "act" ? <Dot status="doing" label={task.word.word} /> : task.word.word} #{task.key}
          </a>
        ) : (
          <span
            className={`v3-st ${stClass(task.word.tone)}`}
            role="status"
            title={task.word.detail}
            aria-label={`${task.word.word} #${task.key}`}
          >
            {task.word.tone === "act" ? <Dot status="doing" label={task.word.word} /> : task.word.word} #{task.key}
          </span>
        )
      ) : (
        state && (
          <span className={`v3-st ${state.tone}`} role="status" title={"detail" in state ? state.detail : undefined} aria-label={state.word}>
            {state.tone === "act" ? <Dot status="doing" label={state.word} /> : state.word}
          </span>
        )
      )}
    </>
  );
}
