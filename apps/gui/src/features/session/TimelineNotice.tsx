import type { ReactNode } from "react";
import type { AgentExit } from "@bindings/AgentExit";
import { errorPresentation } from "../../lib/errors";
import { clock, full as time } from "../../lib/time";
import { CopyButton } from "../../ui/CopyControls";
import type { NoticeEntry } from "./TimelineNoticeModel";
import styles from "./TimelineNotice.module.css";

/** Diagnostic disclosure is reachable with a tap and preserves the original text for copying. */
function Diagnostic({ message, at }: { message: string; at?: string }) {
  return (
    <div className={styles.diagnostic}>
      {at && <time dateTime={at}>{time(at)}</time>}
      <pre data-error-detail className={styles.detail}>{message}</pre>
      <CopyButton text={message} title="复制错误详情" className={styles.control} />
    </div>
  );
}

/** Shared compact error presentation for timeline, delivery and dock actions. */
export function SessionError({
  message,
  exit,
  summary,
  prefix,
  dock,
  attempts,
  children,
}: {
  message: string;
  exit?: AgentExit | null;
  summary?: string;
  prefix?: string;
  dock?: boolean;
  attempts?: readonly NoticeEntry[];
  children?: ReactNode;
}) {
  const presentation = errorPresentation(message, exit, summary);
  const repeated = attempts && attempts.length > 1;
  return (
    <div className={`${styles.notice} ${styles.error} ${dock ? styles.dock : ""}`} role="alert">
      <div className={styles.body}>
        <div className={styles.heading}>
          <strong>{prefix}{presentation.summary}</strong>
          {repeated && <span className={styles.meta}>{attempts.length} 次</span>}
          {children}
        </div>
        {(presentation.detail !== undefined || repeated) && (
          <details className={styles.disclosure}>
            <summary>查看详情</summary>
            {repeated
              ? attempts.map(attempt => <Diagnostic key={attempt.id} at={attempt.at} message={attempt.message} />)
              : presentation.detail !== undefined && <Diagnostic message={presentation.detail} />}
          </details>
        )}
      </div>
    </div>
  );
}

export function TimelineNoticeRow({ notice, attempts }: { notice: NoticeEntry; attempts?: readonly NoticeEntry[] }) {
  const last = attempts?.at(-1) ?? notice;
  const stamp = <time className={styles.meta} dateTime={last.at} title={time(last.at)}>{clock(last.at)}</time>;
  if (notice.level === "error") {
    return (
      <div data-timeline-notice={notice.id} data-notice-level={notice.level} className={styles.timeline}>
        <SessionError message={notice.message} exit={notice.exit} attempts={attempts}>{stamp}</SessionError>
      </div>
    );
  }
  return (
    <div data-timeline-notice={notice.id} data-notice-level={notice.level} className={`${styles.notice} ${notice.level === "warning" ? styles.warning : styles.info}`} role="status">
      <div className={styles.heading}>
        <span>{notice.message}</span>
        {stamp}
      </div>
    </div>
  );
}
