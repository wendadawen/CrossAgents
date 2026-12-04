import { createContext, useContext } from "react";
import type { Agent } from "@bindings/Agent";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Attachment } from "@bindings/Attachment";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import { TurnFiles } from "../../ui/Attachments";
import { CopyButton } from "../../ui";
import { Prose, useFileScope } from "../../ui/Prose";
import { isPerson } from "../../lib/conversation";
import { queueSourceLabel } from "../../lib/queueSource";
import { MessageTimestamp } from "./MessageTimestamp";
import { PersonMessage } from "./SessionMessage";
import styles from "./Steer.module.css";
import msgStyles from "./SessionMessage.module.css";
import rw from "../../ui/RunWidgets.module.css";

type Steer = Extract<TranscriptItem, { type: "steer" }>;

/** The turn around this item has ended: a message still unread will not be read in it. */
export const TurnEnded = createContext(false);

/**
 * An accepted insertion keeps its source and independently recorded acceptance and read times.
 * A missing read report remains unconfirmed after the execution ends.
 */
export function SteerItem({ item, agents = [] }: { item: TranscriptItem | Extract<TimelineEntry, { kind: "unattached_steer" }>; agents?: Agent[] }) {
  const ended = useContext(TurnEnded);
  if ("type" in item && item.type !== "steer") return null;
  const unattached = !("type" in item);
  const acceptedAt = unattached ? item.at : item.accepted_at;
  const person = isPerson(item.from);
  const source = person ? undefined : item.from?.kind === "notice" ? "系统通知" : item.from?.kind === "orchestrator" ? "编排" : queueSourceLabel(item.from, agents);
  const status = unattached ? "所属执行未知" : !item.read_at ? (ended ? "本轮已结束，未确认模型读取" : "已插入，等待模型读取") : undefined;
  const content = <>
    {source && <div className="turn-note">插话 · {source}</div>}
    <div className={`${person ? "bubble " + msgStyles.bubbleMd : ""} ${!item.read_at && person ? styles.steerWaiting : ""}`}>
      <div className="bubble-text"><Prose text={item.text} /></div>
      {(item.read_at || ended || unattached) && <div className="bubble-foot">
        <CopyButton className="msg-copy" text={item.text} iconOnly title="复制这条消息的 markdown 原文" />
      </div>}
    </div>
    <SteerFiles item={item} />
    <div className={`turn-note ${msgStyles.steerTimes}`}>
      <span>接收 <MessageTimestamp at={acceptedAt} kind="received" /></span>
      {item.read_at && <span>读取 <MessageTimestamp at={item.read_at} kind="read" /></span>}
    </div>
    {status && <span className={ended ? `${styles.steerNote} ${styles.steerLost}` : styles.steerNote}>{status}</span>}
  </>;
  return <div data-steer={item.message_id}>{person ? <PersonMessage>{content}</PersonMessage> : content}</div>;
}

/**
 * The files it carried. Images are fetched per agent, and Session.tsx hands this item only the
 * item itself: a session's own page names its agent in the file scope, a run's or task's scope
 * does not, so there the files show as cards instead of thumbnails.
 */
function SteerFiles({ item }: { item: Pick<Steer, "attachments"> }) {
  const scope = useFileScope();
  const files = item.attachments ?? [];
  if (!files.length) return null;
  const agent = scope?.kind === "agent" ? scope.agent : undefined;
  return agent ? <TurnFiles agent={agent} files={files} /> : <FileCards files={files} />;
}

function FileCards({ files }: { files: Attachment[] }) {
  return (
    <div className={`${rw.turnFilesList} ${styles.steerFiles}`}>
      {files.map((f) => (
        <span key={f.id + f.name} className={`file-chip ${rw.fileChip}`} title={`${f.path} · ${f.mime}`}>
          <span className={rw.fileName}>{f.name}</span>
          <span className={`muted ${rw.tiny}`}>{Math.max(1, Math.round(f.size / 1024))} KB</span>
        </span>
      ))}
    </div>
  );
}
