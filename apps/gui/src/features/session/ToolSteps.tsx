import { useEffect, useMemo, useState } from "react";
import { ChevronRight } from "lucide-react";
import { toolKeyString } from "../../lib/toolcallObservation";
import { failed, type Step } from "../../lib/workGroups";
import { StepProducts } from "./StepProducts";
import { OneLine } from "../../ui";
import { summarizeProcessSteps } from "./processModel";
import { approvalPresentation } from "./approvalModel";
import { ToolStep } from "./ToolStep";
import styles from "./Session.module.css";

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

function StepRow({ step, cwd }: { step: Step; cwd?: string }) {
  if (step.type === "output") {
    return (
      <details className="thought">
        <summary>推理</summary>
        <div className="body">{step.text}</div>
      </details>
    );
  }
  if (step.type === "permission") {
    const presentation = approvalPresentation();
    return (
      <OneLine tone={presentation.tone} icon={<span>?</span>} title={step.title}
        summary={presentation.label}>
        {presentation.delivery}
      </OneLine>
    );
  }
  return <ToolStep step={step} cwd={cwd} />;
}
