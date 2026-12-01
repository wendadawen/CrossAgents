import { useEffect, useRef, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { AgentExit } from "@bindings/AgentExit";
import type { Capabilities } from "@bindings/Capabilities";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { RunDetail } from "@bindings/RunDetail";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { Icon } from "../../components";
import { questionsFrom } from "../../lib/conversation";
import { errorHint } from "../../lib/errors";
import { isModerationError } from "../../lib/moderation";
import { lookupQuestion, pending } from "../../lib/questionRoute";
import { usePlatform } from "../../platform";
import { QuestionCards, useQuestions } from "../../questions";
import { replaceNavigate } from "../../router";
import { NeedsYouStrip, RunStrip } from "../../strips";
import { Composer, QueuePanel } from "../../views/SessionComposer";
import { SessionModeration } from "../../views/SessionModeration";
import styles from "./Session.module.css";

/** Bottom dock of a conversation: pending questions, strips, queue, error/moderation bars, and composer. */
export function SessionDock({
  name,
  agent,
  capabilities,
  driver,
  delivery,
  transcriptError,
  transcriptExit,
  everyone,
  runs,
  queued,
  pendingPlans,
  liveRuns,
  mates,
  poisoned,
  cite,
  questionId,
  hasSide,
  hasOnClose,
  sidebarDocked,
  narrow,
  onPlanDone,
  onUnarchive,
  onFocusComposer,
}: {
  name: string;
  agent: Agent;
  capabilities: Capabilities | null;
  driver: string | null;
  delivery: DeliveryStatus;
  transcriptError?: string | null;
  transcriptExit?: AgentExit;
  everyone: Agent[];
  runs: RunDetail[];
  queued: TranscriptTurn[];
  pendingPlans: RunDetail[];
  liveRuns: RunDetail[];
  mates: Agent[];
  poisoned?: TranscriptTurn;
  cite?: { n: number; text: string };
  questionId?: string;
  hasSide: boolean;
  hasOnClose: boolean;
  sidebarDocked: boolean;
  narrow: boolean;
  onPlanDone: () => void;
  onUnarchive: () => void;
  onFocusComposer: () => void;
}) {
  const touch = usePlatform().input === "touch";
  const questions = useQuestions();
  const questionArea = useRef<HTMLDivElement>(null);
  const questionLookup = lookupQuestion({
    id: questionId,
    items: questions.data?.items,
    loading: questions.loading,
    error: questions.error,
  });
  const [handledNote, setHandledNote] = useState(false);
  useEffect(() => setHandledNote(false), [name]);
  useEffect(() => {
    if (!questionId) return;
    if (questionLookup === "handled") {
      setHandledNote(true);
      replaceNavigate("s", name);
    } else if (questionLookup === "open") {
      setHandledNote(false);
    }
  }, [questionId, questionLookup, name]);
  useEffect(() => {
    if (!questionId || !questions.data) return;
    const index = questionsFrom(pending(questions.data.items), agent.id).findIndex((item) => item.id === questionId);
    if (index < 0) return;
    const area = questionArea.current;
    if (!area) return;
    let done = false;
    const locate = () => {
      if (done) return;
      const card = area.querySelectorAll<HTMLElement>(".asks > .ask")[index];
      if (!card) {
        if (index >= 3) area.querySelector<HTMLButtonElement>(".tools-more")?.click();
        return;
      }
      done = true;
      card.id = `human-item-${questionId}`;
      card.scrollIntoView({ block: "nearest" });
      const input = card.querySelector<HTMLElement>("input, textarea");
      if (touch || !input) card.tabIndex = -1;
      (touch ? card : input ?? card).focus();
    };
    const observer = new MutationObserver(locate);
    observer.observe(area, { childList: true, subtree: true });
    locate();
    return () => observer.disconnect();
  }, [questionId, questions.data, agent.id, touch]);

  return (
    <div className={`dock ${styles.dock}`}>
      {!hasOnClose && !hasSide && (
        <div className="dock-asks" ref={questionArea}>
          <QuestionCards agents={everyone} from={agent.id} />
          {questionLookup === "failed" && <p role="alert" className="question-missing">没能读取待办：{questions.error}</p>}
          {questionLookup === "missing" && (
            <p role="alert" className="question-missing">找不到这条待办：它可能已过期或已被删除。</p>
          )}
          {handledNote && <p role="status" className="question-missing question-handled">这条待办已经处理了。</p>}
        </div>
      )}
      {!hasOnClose && !sidebarDocked && !narrow && <NeedsYouStrip agents={everyone} tree={runs} />}
      {!hasSide && <RunStrip runs={liveRuns} agents={everyone} />}
      <QueuePanel agent={agent} agents={everyone} queued={queued} delivery={delivery} compact={narrow} />
      {agent.status === "error" && transcriptError && !isModerationError(transcriptError) && (
        <div className="error-bar" role="alert" title={transcriptError}>
          <strong>{errorHint(transcriptError, transcriptExit)}</strong>
          <span className="mono small">{transcriptError}</span>
        </div>
      )}
      {poisoned && !agent.archived_at && (
        <SessionModeration agent={agent} turn={poisoned} onCarryOn={onFocusComposer} />
      )}
      {agent.archived_at ? (
        <div className="archived-bar">
          <Icon name="archive" size={14} />
          <span>这个对话已归档，它的团队也一起停下了。恢复后可以继续。</span>
          <button onClick={onUnarchive}>恢复对话</button>
        </div>
      ) : (
        <Composer
          agent={agent}
          capabilities={capabilities}
          driver={driver}
          delivery={delivery}
          cite={cite}
          plans={pendingPlans}
          onPlanDone={onPlanDone}
          mates={mates}
        />
      )}
    </div>
  );
}
