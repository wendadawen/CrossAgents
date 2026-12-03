import { useEffect, useRef, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { AgentExit } from "@bindings/AgentExit";
import type { Capabilities } from "@bindings/Capabilities";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { ListQuestionsResponse } from "@bindings/ListQuestionsResponse";
import type { RunDetail } from "@bindings/RunDetail";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { Icon } from "../../ui";
import { questionsFrom } from "../../lib/conversation";
import { errorHint } from "../../lib/errors";
import { isModerationError } from "../../lib/moderation";
import { lookupQuestion, pending } from "../../lib/questionRoute";
import { usePlatform } from "../../platform";
import { QuestionCards } from "../../ui/QuestionCards";
import { replaceNavigate } from "../../state/router";
import { QueuePanel } from "./QueuePanel";
import { Composer } from "./SessionComposer";
import { SessionModeration } from "./SessionModeration";
import styles from "./Session.module.css";

/** Bottom dock of a conversation: pending questions, queue, error/moderation bars, and composer. */
export function SessionDock({
  name,
  team,
  startRoundWorkId,
  agent,
  capabilities,
  driver,
  delivery,
  transcriptError,
  transcriptExit,
  everyone,
  questions,
  queued,
  pendingPlans,
  mates,
  poisoned,
  cite,
  questionId,
  questionRoundId,
  hasSide,
  narrow,
  onPlanDone,
  onUnarchive,
  onFocusComposer,
  onNewChat,
  onAnswerQuestion,
  onDismissQuestion,
}: {
  name: string;
  team: boolean;
  startRoundWorkId?: string;
  agent: Agent;
  capabilities: Capabilities | null;
  driver: string | null;
  delivery: DeliveryStatus;
  transcriptError?: string | null;
  transcriptExit?: AgentExit;
  everyone: Agent[];
  questions: { data?: ListQuestionsResponse; loading: boolean; error?: string };
  queued: TranscriptTurn[];
  pendingPlans: RunDetail[];
  mates: Agent[];
  poisoned?: TranscriptTurn;
  cite?: { n: number; text: string };
  questionId?: string;
  questionRoundId?: string;
  hasSide: boolean;
  narrow: boolean;
  onPlanDone: () => void;
  onUnarchive: () => Promise<unknown> | void;
  onFocusComposer: () => void;
  onNewChat?: (wsKey: string) => void;
  onAnswerQuestion: (itemId: string, value: string) => Promise<void>;
  onDismissQuestion: (itemId: string) => Promise<void>;
}) {
  const touch = usePlatform().input === "touch";
  const questionArea = useRef<HTMLDivElement>(null);
  const mountedRef = useRef(true);
  const [unarchiving, setUnarchiving] = useState(false);
  const [unarchiveError, setUnarchiveError] = useState<string>();
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  useEffect(() => {
    setUnarchiving(false);
    setUnarchiveError(undefined);
  }, [agent.id, agent.archived_at]);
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
      replaceNavigate("s", name, ...(questionRoundId ? ["round", questionRoundId] : []));
    } else if (questionLookup === "open") {
      setHandledNote(false);
    }
  }, [questionId, questionLookup, name, questionRoundId]);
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
      observer.disconnect();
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
      {!hasSide && (
        <div className="dock-asks" ref={questionArea}>
          <QuestionCards
            items={questions.data?.items ?? []}
            agents={everyone}
            from={agent.id}
            onAnswer={onAnswerQuestion}
            onDismiss={onDismissQuestion}
          />
          {questionLookup === "failed" && <p role="alert" className="question-missing">没能读取待办：{questions.error}</p>}
          {questionLookup === "missing" && (
            <p role="alert" className="question-missing">找不到这条待办：它可能已过期或已被删除。</p>
          )}
          {handledNote && <p role="status" className="question-missing question-handled">这条待办已经处理了。</p>}
        </div>
      )}
      <QueuePanel agent={agent} agents={everyone} queued={queued} delivery={delivery} compact={narrow} />
      {agent.status === "error" && transcriptError && !isModerationError(transcriptError) && (
        <div className={styles.errorBar} role="alert" title={transcriptError}>
          <strong>{errorHint(transcriptError, transcriptExit)}</strong>
          <span className={`mono small ${styles.errorBarMono}`}>{transcriptError}</span>
        </div>
      )}
      {poisoned && !agent.archived_at && (
        <SessionModeration agent={agent} turn={poisoned} onCarryOn={onFocusComposer} onNewChat={onNewChat} />
      )}
      {agent.archived_at ? (
        <>
          <div className={styles.archivedBar}>
            <Icon name="archive" size={14} />
            <span>{team ? "工作组会话已归档。" : "对话已归档。"}恢复后可以继续。</span>
            <button
              disabled={unarchiving}
              onClick={async () => {
                if (unarchiving) return;
                setUnarchiving(true);
                setUnarchiveError(undefined);
                try {
                  await onUnarchive();
                } catch (err) {
                  if (mountedRef.current) setUnarchiveError(err instanceof Error ? err.message : String(err));
                } finally {
                  if (mountedRef.current) setUnarchiving(false);
                }
              }}
            >
              {unarchiving ? "恢复中…" : "恢复对话"}
            </button>
          </div>
          {unarchiveError && (
            <div className={styles.errorBar} role="alert">
              <span>{unarchiveError}</span>
            </div>
          )}
        </>
      ) : (
        <Composer
          agent={agent}
          startRoundWorkId={startRoundWorkId}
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
