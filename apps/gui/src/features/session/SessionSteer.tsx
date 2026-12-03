import { createContext, useContext } from "react";
import type { Attachment } from "@bindings/Attachment";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import { TurnFiles } from "../../ui/Attachments";
import { CopyButton } from "../../ui";
import { Prose, useFileScope } from "../../ui/Prose";
import { PersonMessage } from "./SessionMessage";
import styles from "./Steer.module.css";
import msgStyles from "./SessionMessage.module.css";
import rw from "../../ui/RunWidgets.module.css";

type Steer = Extract<TranscriptItem, { type: "steer" }>;

/** The turn around this item has ended: a message still unread will not be read in it. */
export const TurnEnded = createContext(false);

/**
 * A message handed to the running turn. Until the
 * model reads it, it is a pale dashed bubble — inserted, not yet part of the conversation; once
 * read it is an ordinary message of yours, with its files. A turn that ended without reading it
 * says so, and the text can be copied to send again.
 */
export function SteerItem({ item }: { item: TranscriptItem }) {
  const ended = useContext(TurnEnded);
  if (item.type !== "steer") return null;
  return (
    <PersonMessage>
      {item.read ? (
        // Read: an ordinary message of yours, the same as Bubble's.
        <div className={`bubble ${msgStyles.bubbleMd}`}>
          <div className="bubble-text">
            <Prose text={item.text} />
          </div>
          <div className="bubble-foot">
            <CopyButton className="msg-copy" text={item.text} iconOnly title="复制这条消息的 markdown 原文" />
          </div>
        </div>
      ) : (
        <div className={styles.steerInserted}>
          <div className={`bubble ${msgStyles.bubbleMd} ${styles.steerWaiting}`}>
            <div className="bubble-text">
              <Prose text={item.text} />
            </div>
            {ended && (
              <div className="bubble-foot">
                <CopyButton className="msg-copy" text={item.text} iconOnly title="复制这条消息的 markdown 原文" />
              </div>
            )}
          </div>
          <span className={ended ? `${styles.steerNote} ${styles.steerLost}` : styles.steerNote}>{ended ? "模型没有读到这条插话，需要的话请重新发送" : "已插入，等待模型读取"}</span>
        </div>
      )}
      <SteerFiles item={item} />
    </PersonMessage>
  );
}

/**
 * The files it carried. Images are fetched per agent, and Session.tsx hands this item only the
 * item itself: a session's own page names its agent in the file scope, a run's or task's scope
 * does not, so there the files show as cards instead of thumbnails.
 */
function SteerFiles({ item }: { item: Steer }) {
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
