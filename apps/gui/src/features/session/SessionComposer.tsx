import { useEffect } from "react";
import type { Agent } from "@bindings/Agent";
import type { Capabilities } from "@bindings/Capabilities";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { RunDetail } from "@bindings/RunDetail";
import { ErrorBox, InfoTip, Vendor, VendorMark } from "../../ui";
import { Composer as ComposerCard, ComposerAction } from "../../ui/Composer";
import { PlanDock } from "./PlanDock";
import { ModelEffortPicks } from "./ModelPick";
import { useComposerState } from "./useComposerState";
import styles from "./Session.module.css";

export function Composer({
  agent,
  startRoundWorkId,
  capabilities,
  driver,
  delivery,
  cite,
  plans,
  onPlanDone,
  mates,
}: {
  agent: Agent;
  startRoundWorkId?: string;
  capabilities: Capabilities | null;
  driver: string | null;
  /** The hub's delivery state: the one word on whether a message would wait. */
  delivery: DeliveryStatus;
  /** Text to quote into the draft; each new `n` is appended once. */
  cite?: { n: number; text: string };
  plans: RunDetail[];
  onPlanDone: () => void;
  /** Agents @ offers, besides the models. */
  mates: Agent[];
}) {
  const s = useComposerState({ agent, startRoundWorkId, capabilities, driver, delivery, cite, plans, mates });
  const { ref, touch, narrow, plan } = s;

  useEffect(() => {
    if (!touch && !plan) ref.current?.focus();
  }, [agent.id, plan, touch, ref]);

  if (plan) {
    return <PlanDock key={plan.run.id} run={plan.run} onDone={onPlanDone} onReply={() => s.setDeferred([...s.deferred, plan.run.id])} />;
  }

  const stopping = s.canInterrupt && !s.draft.trim() && !s.files.held.length;

  return (
    <div className={styles.composerWrap}>
      {s.error && <ErrorBox error={s.error} />}
      {s.compact.error && <ErrorBox error={s.compact.error} />}
      {plans.length > 0 && (
        <button type="button" className={styles.dockRecall} onClick={() => s.setDeferred([])}>
          <span className="disclosure" aria-hidden="true">
            ▴
          </span>
          Plan 待审批 · {plans[0].run.plan.length} 个任务 · 展开审批
        </button>
      )}
      <ComposerCard
        inputRef={ref}
        value={s.draft}
        onChange={s.setDraft}
        onKeyDown={s.onKey}
        inputProps={s.slash.textarea}
        menus={[s.slash, s.mention]}
        files={s.files}
        draftNote={s.keepNote}
        placeholder={s.placeholder}
        status={s.compact.busy && <span className="muted small">压缩中…</span>}
        leading={
          <>
            {agent.plugin === "external" ? (
              narrow ? <span title={agent.model ?? "外部会话"}><VendorMark plugin={agent.plugin} size={16} /></span> : (
                <span className="chip"><Vendor plugin={agent.plugin} model={agent.model} /></span>
              )
            ) : (
              <ModelEffortPicks agent={agent} compact={narrow} />
            )}
            {agent.plugin !== "external" && s.files.picker}
          </>
        }
        trailing={!narrow && s.shortcutHint && <InfoTip label="快捷键说明" text={s.shortcutHint} />}
        action={stopping ? (
          <ComposerAction
            stop
            onClick={s.interrupt}
            title={s.shortcutHint || "打断 AI 当前这轮输出，保留会话与排队消息（Esc）"}
            aria-label="停止回复"
          />
        ) : (
          <ComposerAction
            disabled={s.busy || (!s.draft.trim() && !s.files.held.length)}
            onClick={() => void s.send()}
            title={s.shortcutHint || "发送"}
            aria-label="发送"
          />
        )}
      />
    </div>
  );
}
