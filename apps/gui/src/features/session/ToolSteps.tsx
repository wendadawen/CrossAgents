import { useEffect, useMemo, useState } from "react";
import { ChevronRight, Image as ImageIcon } from "lucide-react";
import { ChangeStat } from "../../ui/DiffView";
import { parseDiff, tailLines } from "../../lib/diff";
import { firstLine } from "../../lib/text";
import { toolChanges, toolError, toolPresentation, toolShowsStat, toolKeyString } from "../../lib/toolcall";
import { extractToolImagePaths, extractToolImages } from "../../lib/toolimages";
import { failed, stepLine, type Step } from "../../lib/workGroups";
import { StepProducts } from "./StepProducts";
import { Icon, OneLine } from "../../ui";
import { needsToolDetail, summarizeProcessSteps } from "./model";
import { ToolDetailView, formatStepDuration as took } from "./ToolDetailView";
import type { ToolCall } from "./types";
import styles from "./Session.module.css";
import rw from "../../ui/RunWidgets.module.css";

export { ActionCard } from "./ActionCard";
export { ToolDetailView } from "./ToolDetailView";

const LIVE_LINES = 4;

/** A run of tool calls, commands, file reads and reasoning: folded to one 「过程」 entry. */
export function Steps({
  steps,
  cwd,
  live,
}: {
  steps: Step[];
  cwd?: string;
  live?: (id: string | null) => void;
}) {
  const [open, setOpen] = useState(false);
  const newest = steps[steps.length - 1];
  const shown = open && newest?.type === "tool_call" && newest.key ? toolKeyString(newest.key) : null;
  useEffect(() => {
    live?.(shown);
  }, [live, shown]);
  const bad = steps.some(failed);
  const summary = useMemo(() => summarizeProcessSteps(steps), [steps]);
  return (
    <div className={`${styles.steps} ca-proc ${styles.proc}`}>
      <button
        type="button"
        className={`ca-proc-toggle ${styles.procToggle} ${bad ? `bad ${styles.procToggleBad}` : ""}`}
        onClick={() => setOpen(!open)}
        aria-expanded={open}
        title={bad ? `${summary}（有一步没有成功，展开看原因）` : summary}
      >
        <ChevronRight size={14} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className={`ca-proc-chev ${styles.procChev}`} />
        <span className={styles.procSummary}>{summary}</span>
      </button>
      {open && (
        <div className={`ca-proc-list ${styles.procList}`}>
          {steps.map((s, i) => (
            <StepRow key={i} step={s} cwd={cwd} />
          ))}
          <StepProducts steps={steps} />
        </div>
      )}
    </div>
  );
}

export function StepRow({ step, cwd }: { step: Step; cwd?: string }) {
  if (step.type === "output") {
    return (
      <details className="thought">
        <summary>推理</summary>
        <div className="body">{step.text}</div>
      </details>
    );
  }
  if (step.type === "permission") {
    const allowed = step.decision === "allow" || step.decision === "allow_for_session";
    return (
      <div className="tool" title={`${step.kind} · ${step.decision}`}>
        <span className={allowed ? rw.pass : rw.fail}>{allowed ? "✓" : "✕"}</span>
        <span className="title muted">
          {allowed ? "已授权" : "已拒绝"}：{step.title}
        </span>
      </div>
    );
  }
  return <ToolStep step={step} cwd={cwd} />;
}

/** One tool call; a click opens what it did (output, exit code, diffs, arguments). */
export function ToolStep({ step, cwd }: { step: ToolCall; cwd?: string }) {
  const [open, setOpen] = useState(false);
  const d = step.detail;
  const presentation = toolPresentation(step);
  const running = presentation.tone === "running";
  const bad = presentation.tone === "danger" || presentation.tone === "warn";
  const changes = toolChanges(step).flatMap((c) => parseDiff(c.diff, c.path));
  const hasImages =
    (!!d?.result && extractToolImages(d.result).images.length > 0) ||
    (!!d?.arguments && extractToolImagePaths(d.arguments).length > 0);
  const more = !!(d || step.output || needsToolDetail(step));
  if (bad) {
    const reason = firstLine(hasImages ? extractToolImages(toolError(step) ?? "").text : toolError(step));
    return (
      <div className={`${rw.toolStep} failed`}>
        <OneLine
          tone={presentation.tone}
          icon={
            <>
              {presentation.tone === "danger" ? <Icon name="close" size={13} /> : <span>{presentation.state === "unknown" ? "?" : "–"}</span>}
              {hasImages && (
                <span className="tool-image-indicator" aria-label="含图片">
                  <ImageIcon size={14} />
                </span>
              )}
            </>
          }
          title={stepLine(step, cwd)}
          summary={[presentation.label, presentation.state === "failed" && presentation.exitCode !== undefined ? `退出 ${presentation.exitCode}` : undefined, reason].filter(Boolean).join("，")}
        >
          {more ? <ToolDetailView step={step} changes={changes} /> : undefined}
        </OneLine>
      </div>
    );
  }
  const tone = running ? "accent pulse" : "ok";
  const live = running && step.output ? tailLines(step.output, LIVE_LINES) : undefined;
  return (
    <div className={rw.toolStep}>
      <button
        className={`tool ${rw.toolBtn}`}
        onClick={() => more && setOpen(!open)}
        aria-expanded={more ? open : undefined}
        disabled={!more}
        title={step.title}
      >
        <span className={`dot ${tone}`} />
        <span className="title">{stepLine(step, cwd)}</span>
        {presentation.state === "pending" && <span className={`muted ${rw.tiny}`}>{presentation.label}</span>}
        {hasImages && (
          <span className="tool-image-indicator" aria-label="含图片">
            <ImageIcon size={14} />
          </span>
        )}
        {d?.duration_ms != null && <span className={`muted ${rw.tiny}`}>{took(d.duration_ms)}</span>}
        {toolShowsStat(step) && changes.length > 0 && <ChangeStat files={changes} />}
        {more && (
          <span className="disclosure muted" aria-hidden="true">
            {open ? "▾" : "▸"}
          </span>
        )}
      </button>
      {live && !open && <pre className="out live">{live.text}</pre>}
      {open && <ToolDetailView step={step} changes={changes} />}
    </div>
  );
}
