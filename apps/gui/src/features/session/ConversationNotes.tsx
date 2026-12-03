import type { Agent } from "@bindings/Agent";
import type { RunDetail } from "@bindings/RunDetail";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import { errorHint } from "../../lib/errors";
import { runHash } from "../../lib/routes";
import { segmentAnchor, type SegmentMark } from "../../lib/segments";
import { activityWord } from "../../lib/taskWord";
import { runState } from "../../lib/taskState";
import { displayName, firstLine } from "../../lib/text";
import { clock, full as time } from "../../lib/time";
import { chatTitleOf, goesByName } from "../../lib/workGroup";
import type { WorkDecision } from "../../lib/workNotes";
import { Icon } from "../../ui";
import type { Execution, RoundMark } from "./types";
import styles from "./Session.module.css";
import workStyles from "./WorkSide.module.css";
import sl from "./StreamLayout.module.css";

export { SwitchNote } from "./SwitchNote";
export type { RoundMark };

/** Empty conversation welcome banner before the first turn. */
export function ConversationEmpty({ agent, members }: { agent: Agent; members?: Set<string> }) {
  const named = goesByName(agent, members ?? new Set());
  return (
    <div className="empty">
      <h1>{named ? `和 ${displayName(agent)} 开始对话` : chatTitleOf(agent)}</h1>
      <p>
        <code title={agent.model ? `${agent.plugin}/${agent.model}` : agent.plugin}>{agent.cwd}</code>
      </p>
    </div>
  );
}

const ROUND_STATE_TONE: Record<string, string> = {
  accent: workStyles.stateAccent,
  ok: workStyles.stateOk,
  warn: workStyles.stateWarn,
  danger: workStyles.stateDanger,
  muted: workStyles.stateMuted,
};

/** Only the lead's note: a teammate's tasks are segments of its own conversation, marked in it. */
export function WorkContext({ led, execution: x }: { led: RunDetail[]; execution?: Execution }) {
  const lead = led.find(({ run }) => run.id === x?.run_id);
  if (!lead?.run.lead_note) return null;
  return (
    <div className={workStyles.workContext}>
      <span>{lead.run.lead_note}</span>
    </div>
  );
}

function MarkDivider({
  anchor,
  label,
  href,
  title,
  state,
  at,
  tip,
}: {
  anchor: { id: string; data: Record<string, string> };
  label: string;
  href?: string;
  title: string;
  state: { glyph: string; word: string; tone: string; detail?: string };
  at: string;
  tip?: string;
}) {
  return (
    <div className={workStyles.roundNote} id={anchor.id} {...anchor.data} role="separator" aria-label={`${label} ${title}，${state.word}`}>
      <span className={workStyles.roundRule} aria-hidden="true" />
      {href ? (
        <a className={workStyles.roundLabel} href={href} title={tip}>
          {label}
        </a>
      ) : (
        <span className={workStyles.roundLabel} title={tip}>
          {label}
        </span>
      )}
      <span className={workStyles.roundTitle} title={title}>
        {title}
      </span>
      <span className={`${workStyles.roundState} ${ROUND_STATE_TONE[state.tone] ?? ""}`.trim()} title={state.detail}>
        <span aria-hidden="true">{state.glyph}</span> {state.word}
      </span>
      <span className={workStyles.roundAt} title={time(at)}>
        {clock(at)}
      </span>
      <span className={workStyles.roundRule} aria-hidden="true" />
    </div>
  );
}

/** Where a round of the work group began or ended: 第 N 轮 · title · its state. */
export function RoundDivider({ round }: { round: RoundMark & { round_id?: string; edge?: "start" | "end" } }) {
  const lifecycle = runState(round.status);
  const live = round.status === "running" || round.status === "planning" ? activityWord(round.activity) : undefined;
  const state = live ? { glyph: live.tone === "act" ? "●" : "○", word: live.word, tone: live.tone === "act" ? "accent" : live.tone === "back" || live.tone === "you" ? "warn" : "muted", detail: live.detail } : lifecycle;
  const word = state.tone === "ok" ? "完成" : state.word;
  const edge = round.edge ?? "start";
  return (
    <MarkDivider
      anchor={{ id: `round-${edge}-${round.id}`, data: { "data-round": round.id } }}
      label={`第 ${round.n} 轮`}
      title={round.title}
      state={{ ...state, word }}
      at={round.at}
    />
  );
}

const SEGMENT_TONE: Record<SegmentMark["word"]["tone"], { glyph: string; tone: string }> = {
  wait: { glyph: "○", tone: "muted" },
  act: { glyph: "●", tone: "accent" },
  check: { glyph: "●", tone: "accent" },
  back: { glyph: "✕", tone: "danger" },
  ok: { glyph: "✓", tone: "ok" },
  you: { glyph: "○", tone: "warn" },
  off: { glyph: "✕", tone: "muted" },
};

/** Where a teammate took or finished a task: #key · title · the task's state. */
export function SegmentDivider({ segment }: { segment: SegmentMark & { edge?: "start" | "end" } }) {
  const look = SEGMENT_TONE[segment.word.tone];
  const edge = segment.edge ?? "start";
  const href =
    segment.work_id || segment.planner
      ? runHash({ id: segment.run_id, work_id: segment.work_id, planner: segment.planner ?? "" }, segment.id)
      : undefined;
  return (
    <MarkDivider
      anchor={{
        id: segmentAnchor(segment.id, edge),
        data: edge === "start" ? { "data-segment": segment.id } : { "data-segment-end": segment.id },
      }}
      label={`#${segment.key}`}
      href={href}
      title={segment.title}
      state={{ ...look, word: segment.word.word, detail: segment.word.detail }}
      at={segment.at}
      tip={segment.role === "reviewer" ? "检查这个任务，点开看任务详情" : "点开看任务详情"}
    />
  );
}

/** A Work this conversation proposed: started (a link to its run) or not. */
export function WorkNote({ work, runs }: { work: WorkDecision; runs?: RunDetail[] }) {
  const title = firstLine(work.title);
  const run = work.run_id ? runs?.find((d) => d.run.id === work.run_id)?.run : undefined;
  return (
    <div className={sl.switchNote} title={`${time(work.at)} · 下一条消息会告诉 agent`}>
      <Icon name="branch" size={13} />
      {run ? (
        <a href={runHash(run)}>开始了一轮「{title}」</a>
      ) : work.run_id ? (
        <span>开始了一轮「{title}」</span>
      ) : (
        <span>没有开始一轮「{title}」</span>
      )}
      <span className={sl.switchAt}>{clock(work.at)}</span>
    </div>
  );
}

/** First-class non-turn timeline notice (driver startup warnings, continuity notices, errors/exits). */
export function TimelineNoticeRow({
  notice,
}: {
  notice: Extract<TimelineEntry, { kind: "notice" }>;
}) {
  const toneClass =
    notice.level === "error"
      ? styles.timelineNoticeErr
      : notice.level === "warning"
        ? styles.timelineNoticeWarn
        : styles.timelineNoticeInfo;
  const headline = notice.level === "error" ? errorHint(notice.message, notice.exit) : undefined;
  return (
    <div
      className={`${styles.timelineNotice} ${toneClass}`}
      data-timeline-notice={notice.id}
      data-notice-level={notice.level}
      role={notice.level === "error" ? "alert" : "status"}
      title={time(notice.at)}
    >
      <div className={styles.timelineNoticeBody}>
        {headline && headline !== notice.message ? (
          <>
            <strong>{headline}</strong>
            <span className={styles.timelineNoticeDetail}>{notice.message}</span>
          </>
        ) : (
          <span>{notice.message}</span>
        )}
      </div>
      <span className="switch-at">{clock(notice.at)}</span>
    </div>
  );
}
