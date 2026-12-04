import { useEffect, useRef, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { Run } from "@bindings/Run";
import { planWaitsForPerson } from "../../lib/policy";
import { PlanDock } from "./PlanDock";
import { ApplyButton } from "./ApplyButton";
import { DetailDisclosure } from "../../ui/DetailDisclosure";
import { errorPresentation } from "../../lib/errors";
import { ErrorBox } from "../../ui";
import { firstSentence } from "../../lib/text";
import { HumanItemCard } from "../../ui/HumanItemCard";
import { canReset, isExhausted, isWaitingForUser } from "../../lib/continuation";
import { usePlatform } from "../../platform";
import { closeTools } from "../../state/panes";
import workStyles from "./WorkSide.module.css";

function LeaderStopped({ run, onContinue }: { run: Run; onContinue: () => Promise<void> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  if (!isExhausted(run) || !canReset(run)) return null;
  async function carryOn() {
    setBusy(true);
    setError(undefined);
    try {
      await onContinue();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className={`v3-ask ${workStyles.workStopped}`}>
      <div className="q">
        <b>Leader 停下了</b>
        {error ? (
          <DetailDisclosure summary={errorPresentation(error).summary} detail={error} />
        ) : run.continuation?.next_step ? (
          <DetailDisclosure summary="当前执行尚未完成，Leader 已暂停推进" detail={run.continuation.next_step} />
        ) : <span>当前执行尚未完成，Leader 已暂停推进</span>}
      </div>
      <button type="button" className="v3-btn primary" disabled={busy} onClick={() => void carryOn()}>
        继续
      </button>
    </div>
  );
}

export function ContextQuestions({ items, agents, questionId, error, onAnswer, onDismiss }: {
  items: HumanItem[];
  agents?: Agent[];
  questionId?: string;
  error?: string;
  onAnswer: (itemId: string, value: string) => Promise<void>;
  onDismiss: (itemId: string) => Promise<void>;
}) {
  const area = useRef<HTMLDivElement>(null);
  const found = items.some((item) => item.id === questionId);
  useEffect(() => {
    if (!questionId || !found) return;
    const card = area.current?.querySelector<HTMLElement>(`[data-context-question="${CSS.escape(questionId)}"]`);
    if (!card) return;
    card.scrollIntoView({ block: "nearest" });
    card.focus({ preventScroll: true });
  }, [questionId, found]);
  if (!items.length && !error) return null;
  return (
    <div className={workStyles.contextQuestions} ref={area}>
      {items.map((item) => (
        <div key={item.id} data-context-question={item.id} tabIndex={-1}>
          <HumanItemCard item={item} agent={agents?.find((agent) => agent.id === item.from)} variant={item.status === "defaulted" ? "question" : "inline"} onAnswer={onAnswer} onDismiss={onDismiss} />
        </div>
      ))}
      {error && <ErrorBox error={error} />}
    </div>
  );
}

export function RunNeedsView({
  run,
  asks,
  agents,
  questionId,
  questionError,
  onPlanDone,
  ending,
  onContinue,
  onAnswer,
  onDismiss,
}: {
  run: Run;
  asks: HumanItem[];
  agents?: Agent[];
  questionId?: string;
  questionError?: string;
  onPlanDone: () => void;
  ending?: ReactNode;
  onContinue: () => Promise<void>;
  onAnswer: (itemId: string, value: string) => Promise<void>;
  onDismiss: (itemId: string) => Promise<void>;
}) {
  const { layout } = usePlatform();
  const reply = () => {
    if (layout !== "wide") closeTools();
    requestAnimationFrame(() => document.querySelector<HTMLTextAreaElement>(".ca-chat .dock .composer textarea")?.focus());
  };
  const paused = run.status === "paused";
  const allowApply = !["cancelled", "failed"].includes(run.status);
  return (
    <section className={`${workStyles.workNeeds} ${workStyles.workNeedsSide}`} aria-label="等你">
      <h3>等你</h3>
      <div className={workStyles.workNeedsBody}>
        {run.status === "awaiting_approval" && planWaitsForPerson(run) && <PlanDock run={run} onDone={onPlanDone} onReply={reply} placement="context" />}
        {paused && (
          <div className="v3-ask">
            <div className="q">
              <b>已暂停</b>
              <StatusDetail text={run.note} fallback="等你决定" />
            </div>
          </div>
        )}
        {isWaitingForUser(run) && (
          <div className="v3-ask">
            <div className="q">
              <b>等待指令</b>
              <StatusDetail text={run.continuation?.next_step} fallback="等待你的进一步指令" />
            </div>
          </div>
        )}
        <LeaderStopped run={run} onContinue={onContinue} />
        <ContextQuestions items={asks} agents={agents} questionId={questionId} error={questionError} onAnswer={onAnswer} onDismiss={onDismiss} />
        {ending}
        {allowApply && <ApplyButton run={run} />}
      </div>
    </section>
  );
}

function StatusDetail({ text, fallback }: { text?: string | null; fallback: string }) {
  const short = firstSentence(text);
  if (!text) return <span>{fallback}</span>;
  if (short === text && text.length <= 60) return <span>{text}</span>;
  return <DetailDisclosure summary={short.length <= 60 ? short : fallback} detail={text} />;
}
