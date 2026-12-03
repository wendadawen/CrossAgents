import { useEffect } from "react";
import type { Agent } from "@bindings/Agent";
import type { Capabilities } from "@bindings/Capabilities";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { RunDetail } from "@bindings/RunDetail";
import { ErrorBox, Icon, InfoTip, Vendor } from "../../ui";
import { HeldFiles } from "../../ui/Attachments";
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
  const { ref, touch, plan } = s;

  useEffect(() => {
    if (!touch && !plan) ref.current?.focus();
  }, [agent.id, plan, touch, ref]);

  if (plan) {
    return <PlanDock key={plan.run.id} run={plan.run} onDone={onPlanDone} onReply={() => s.setDeferred([...s.deferred, plan.run.id])} />;
  }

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
      <div
        className="composer"
        onDrop={s.files.onDrop}
        onDragOver={s.files.onDragOver}
      >
        {s.slash.menu}
        {s.mention.menu}
        <HeldFiles files={s.files.held} onRemove={s.files.remove} />
        {s.keepNote && <div className="small dim">{s.keepNote}</div>}
        <textarea
          {...s.slash.textarea}
          onPaste={s.files.onPaste}
          ref={ref}
          rows={1}
          value={s.draft}
          onChange={(e) => {
            s.setDraft(e.target.value);
            s.slash.sync();
            s.mention.sync();
          }}
          onClick={() => {
            s.slash.sync();
            s.mention.sync();
          }}
          onKeyDown={(e) => s.slash.onKeyDown(e) || s.mention.onKeyDown(e) || s.onKey(e)}
          placeholder={s.placeholder}
        />
        <div className="bar">
          <div className={styles.composerBarChips}>
            {agent.plugin === "external" ? (
              <span className="chip">
                <Vendor plugin={agent.plugin} model={agent.model} />
              </span>
            ) : (
              <ModelEffortPicks agent={agent} />
            )}
            {s.compact.busy && <span className="muted small">压缩中…</span>}
          </div>
          <div className={styles.composerBarActions}>
            {s.shortcutHint && <InfoTip label="快捷键说明" text={s.shortcutHint} />}
            {agent.plugin !== "external" && s.files.picker}
            {/* One button: stop while it works and nothing is typed, else send (which queues). */}
            {s.canInterrupt && !s.draft.trim() && !s.files.held.length ? (
              <button
                type="button"
                className="primary send"
                onClick={s.interrupt}
                title={s.shortcutHint || "打断 AI 当前这轮输出，保留会话与排队消息（Esc）"}
                aria-label="停止回复"
              >
                <Icon name="stop" size={14} />
              </button>
            ) : (
              <button
                type="button"
                className="primary send"
                disabled={s.busy || (!s.draft.trim() && !s.files.held.length)}
                onClick={() => void s.send()}
                title={s.shortcutHint || "发送"}
                aria-label="发送"
              >
                <Icon name="send" size={16} />
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
