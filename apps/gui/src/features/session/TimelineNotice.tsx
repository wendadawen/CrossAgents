import type { ReactNode } from "react";
import type { AgentExit } from "@bindings/AgentExit";
import { errorPresentation } from "../../lib/errors";
import { clock, full as time } from "../../lib/time";
import { DetailDisclosure, DetailText } from "../../ui/DetailDisclosure";
import type { NoticeEntry } from "./TimelineNoticeModel";
import styles from "./TimelineNotice.module.css";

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
          <DetailDisclosure summary="查看详情" className={styles.disclosure}>
            {repeated
              ? attempts.map(attempt => <DetailText key={attempt.id} heading={<time dateTime={attempt.at}>{time(attempt.at)}</time>} text={attempt.message} error />)
              : presentation.detail !== undefined && <DetailText text={presentation.detail} error />}
          </DetailDisclosure>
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
