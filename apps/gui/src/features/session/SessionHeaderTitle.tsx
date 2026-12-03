import type { KeyboardEvent as ReactKeyboardEvent, ReactNode } from "react";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import { activityWord, stClass, type Word } from "../../lib/taskWord";
import type { Agent } from "@bindings/Agent";
import { agentModel, vendorName } from "../../lib/brands";
import { agentStateWord } from "../../lib/conversationMeta";
import { goesByName } from "../../lib/workGroup";
import { navigate } from "../../state/router";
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
            {group ? (
              <span
                className={`${styles.chatWhoLink} ${(topic || titled) && named ? "ca-chat-model" : ""}`.trim()}
                title="这是和 Leader 的对话，放在团队里看；点一下打开它自己的会话页"
                role="link"
                tabIndex={0}
                onClick={() => navigate("s", agent.id)}
                onKeyDown={(e: ReactKeyboardEvent) => {
                  if (e.key === "Enter") navigate("s", agent.id);
                }}
              >
                {model ? (
                  <>
                    {(topic || titled) && named ? "，" : ""}
                    {model}
                  </>
                ) : (
                  <>{(topic || titled) && named ? " · 打开会话" : "打开会话"}</>
                )}
              </span>
            ) : (
              model && (
                <span className={(topic || titled) && named ? "ca-chat-model" : undefined}>
                  {(topic || titled) && named ? "，" : ""}
                  {model}
                </span>
              )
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
          >
            {task.word.word} #{task.key}
          </a>
        ) : (
          <span
            className={`v3-st ${stClass(task.word.tone)}`}
            role="status"
            title={task.word.detail}
          >
            {task.word.word} #{task.key}
          </span>
        )
      ) : (
        state && (
          <span className={`v3-st ${state.tone}`} role="status" title={"detail" in state ? state.detail : undefined}>
            {state.word}
          </span>
        )
      )}
    </>
  );
}
