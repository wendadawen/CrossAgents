import type { ReactNode } from "react";
import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { usePlatform } from "../../platform";
import { DetailDisclosure } from "../../ui/DetailDisclosure";
import { errorPresentation } from "../../lib/errors";
import { Dot } from "../../ui/Dot";
import { firstSentence } from "../../lib/text";
import { stClass, type Word } from "../../lib/taskWord";
import { RailSection } from "./RailSection";
import { linesOf, roundProgress, terminalRunNote } from "./runModel";
import type { Line } from "./types";
import workStyles from "./WorkSide.module.css";

const SEGMENT_TONE: Record<Word["tone"], string> = {
  wait: "",
  act: workStyles.toneAct,
  check: workStyles.toneCheck,
  back: workStyles.toneBack,
  ok: workStyles.toneOk,
  you: workStyles.toneYou,
  off: workStyles.toneOff,
};

function StateWordV3({ word, tip }: { word: Word; tip?: string }) {
  return (
    <span className={`v3-st ${stClass(word.tone)}`} role="status" title={tip} aria-label={word.word}>
      {word.tone === "act" ? <Dot status="doing" label={word.word} /> : word.word}
    </span>
  );
}

/** One row of flexible segments. The header summary uses non-interactive copies. */
function ProgressSegments({ lines, linked = false }: { lines: Line[]; linked?: boolean }) {
  if (!lines.length) return null;
  return (
    <span
      className={workStyles.progressSegments}
      aria-hidden={linked ? undefined : true}
    >
      {lines.map((line) => {
        const className = `${workStyles.progressSegment} ${SEGMENT_TONE[line.word.tone]}`.trim();
        const label = `${line.title}：${line.word.word}`;
        return linked && line.href ? (
          <a key={line.key} className={className} href={line.href} title={label} aria-label={label} />
        ) : (
          <span key={line.key} className={className} title={linked ? label : undefined} role={linked ? "img" : undefined} aria-label={linked ? label : undefined} />
        );
      })}
    </span>
  );
}

function ProgressCount({ progress }: { progress: ReturnType<typeof roundProgress> }) {
  return (
    <span className={workStyles.progressCount} aria-label={`完成 ${progress.done} 个，共 ${progress.total} 个`}>
      {progress.label}
    </span>
  );
}

export function Progress({
  run,
  word,
  tasks,
  lines,
  picker,
}: {
  run: Run;
  word: Word;
  tasks: Task[];
  lines: Line[];
  picker?: ReactNode;
}) {
  const progress = roundProgress(tasks, run.plan.length);
  const note = terminalRunNote(run);
  const reason = note && run.note && note === run.note ? note : undefined;
  const brief = reason && run.status === "failed" ? errorPresentation(reason).summary : firstSentence(reason);
  const tip = !reason && !run.note && !run.continuation?.next_step ? (note ?? word.detail) : undefined;
  return (
    <div className={workStyles.workProg}>
      {picker && <div className={workStyles.workProgTop}>{picker}</div>}
      <RailSection
        id="run-progress"
        title={<StateWordV3 word={word} tip={tip} />}
        aside={progress.label && <ProgressCount progress={progress} />}
        defaultOpen
        compact
      >
        <ProgressSegments lines={lines} linked />
        {reason && (
          <div className={workStyles.progressReason}>
            {brief === reason && reason.length <= 60
              ? <span>{brief}</span>
              : <DetailDisclosure summary={brief.length <= 60 ? brief : "查看详情"} detail={reason} />}
          </div>
        )}
      </RailSection>
    </div>
  );
}

/** Compact progress summary under the narrow conversation title. */
export function ProgressStrip({
  run,
  tasks,
  taskActivity,
  agents,
  inline = false,
  waiting = false,
}: {
  run: Run;
  tasks: Task[];
  taskActivity?: Record<string, ExecutionActivity | undefined>;
  agents?: Agent[];
  inline?: boolean;
  waiting?: boolean;
}) {
  const { layout } = usePlatform();
  if (layout !== "narrow") return null;
  const lines = linesOf(run, tasks, agents, taskActivity);
  const progress = roundProgress(tasks, run.plan.length);
  const you = waiting || lines.some((line) => line.word.tone === "you");
  const label = `${progress.label ?? "进度"}${you ? " · 等你" : ""}`;
  return (
    <span
      className={`${workStyles.workStrip} ${inline ? workStyles.workStripInline : ""}`.trim()}
      role="img"
      aria-label={label}
      title={label}
    >
      <ProgressSegments lines={lines} />
      {progress.label ? <ProgressCount progress={progress} /> : <span>进度</span>}
      {you && <span className={workStyles.workStripYou} aria-hidden="true" />}
    </span>
  );
}
