import { useState, type ReactNode } from "react";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import { activityWord, stClass, type Word } from "../../lib/taskWord";
import type { Agent } from "@bindings/Agent";
import { agentModel, vendorName } from "../../lib/brands";
import { agentStateWord } from "../../lib/conversationMeta";
import type { RosterEntry } from "@bindings/RosterEntry";
import { agentSessionTitle, sessionTitleText, type SessionTitle } from "../../lib/sessionTitle";
import { WorkTitleEditor } from "../../lib/WorkTitleEditor";
import { DetailDisclosure } from "../../ui/DetailDisclosure";
import { Dot } from "../../ui/Dot";
import type { HeaderExtras } from "./viewItems";
import styles from "./Session.module.css";

export function SessionHeaderTitle({
  agent,
  driver,
  narrow,
  identity,
  extras,
  task,
  delivery,
  waitsForPerson,
  onRenameTitle,
}: {
  agent: Agent;
  driver: string | null;
  narrow: boolean;
  identity?: RosterEntry;
  extras?: HeaderExtras;
  task?: { id: string; key: string; href?: string; word: Word };
  delivery: DeliveryStatus;
  waitsForPerson: boolean;
  onRenameTitle: (title: SessionTitle, draft: string) => Promise<unknown>;
}) {
  const own = waitsForPerson ? activityWord("waiting_human") : delivery.state === "turn" || delivery.state === "starting" ? activityWord("working") : agent.status === "error" ? agentStateWord(agent.status) : undefined;
  const state = extras?.state ?? own;
  const title = identity ? agentSessionTitle(identity) : undefined;
  const member = title?.kind === "memberName";
  const model = agentModel(agent);
  const sub: ReactNode = narrow ? extras?.sub : undefined;
  const group = !!extras?.title;
  const showSecondaryName = group && member;
  const taskTip = task && task.word.detail !== task.word.word ? task.word.detail : undefined;
  const taskDetail = taskTip && (taskTip.startsWith("等 ") || taskTip.startsWith("第 ") || task?.word.tone === "back") ? taskTip : undefined;
  const stateDetail = state && "detail" in state && state.detail && state.detail !== state.word ? state.detail : undefined;

  return (
    <>
      <span className={`who-block ca-chat-titles ${styles.chatTitles}`}>
        {group ? (
          extras!.title
        ) : title ? (
          <SessionTitleButton title={title} generated={identity?.name_source === "generated"} onRename={onRenameTitle} />
        ) : (
          <span className="title ca-chat-title">对话</span>
        )}
        {sub ?? (
          <span
            className={`ca-chat-who ${styles.chatWho}`}
            title={!group && driver ? `${vendorName(agent.plugin)}，driver ${driver}` : undefined}
          >
            {showSecondaryName && title && <SessionTitleButton title={title} small generated={identity?.name_source === "generated"} onRename={onRenameTitle} />}
            {model && (
              <span className={showSecondaryName ? "ca-chat-model" : undefined}>
                {showSecondaryName ? "，" : ""}
                {model}
              </span>
            )}
          </span>
        )}
      </span>
      {task ? (
        task.href ? (
          <>
            <a className={`v3-st ${stClass(task.word.tone)}`} role="status" href={task.href} title={taskDetail ? undefined : taskTip}
              aria-label={`${task.word.word} #${task.key}`}>
              {task.word.tone === "act" ? <Dot status="doing" label={task.word.word} /> : task.word.word} #{task.key}
            </a>
            {taskDetail && <DetailDisclosure mode="sheet" triggerClassName="ghost small" summary="详情"
              label={`#${task.key} 状态详情`} detail={taskDetail} />}
          </>
        ) : taskDetail ? (
          <DetailDisclosure mode="sheet" triggerClassName={`v3-st ${stClass(task.word.tone)}`}
            summary={`${task.word.word} #${task.key}`} detail={taskDetail} label={`#${task.key} 状态详情`} />
        ) : (
          <span className={`v3-st ${stClass(task.word.tone)}`} role="status" title={taskTip} aria-label={`${task.word.word} #${task.key}`}>
            {task.word.tone === "act" ? <Dot status="doing" label={task.word.word} /> : task.word.word} #{task.key}
          </span>
        )
      ) : state && (
        stateDetail && (state.tone === "back" || state.tone === "you") ? (
          <DetailDisclosure mode="sheet" triggerClassName={`v3-st ${state.tone}`}
            summary={state.word} label={state.word} detail={stateDetail} />
        ) : (
          <span className={`v3-st ${state.tone}`} role="status" title={stateDetail} aria-label={state.word}>
            {state.tone === "act" ? <Dot status="doing" label={state.word} /> : state.word}
          </span>
        )
      )}
    </>
  );
}

/** The header edits the persisted identity using the shared editor. */
function SessionTitleButton({ title, small = false, generated, onRename }: {
  title: SessionTitle;
  small?: boolean;
  generated?: boolean;
  onRename: (title: SessionTitle, draft: string) => Promise<unknown>;
}) {
  const [editing, setEditing] = useState(false);
  const member = title.kind === "memberName";
  if (editing) {
    return (
      <WorkTitleEditor
        title={title}
        placement={small ? "secondary" : "primary"}
        maxLength={member ? 32 : undefined}
        label={member ? "新名字" : "对话名称"}
        onClose={() => setEditing(false)}
        onSave={(draft) => onRename(title, draft)}
      />
    );
  }
  return (
    <button
      type="button"
      className={small ? "ca-chat-name name-button" : "title ca-chat-title name-button"}
      onClick={() => setEditing(true)}
      title={member && generated ? "名字是自动起的，点一下改名" : "点击改名"}
    >
      {sessionTitleText(title)}
    </button>
  );
}
