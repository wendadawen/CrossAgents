import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useAutoHeight } from "./composer/autoHeight";
import { shortcutPlatform } from "../lib/shortcuts";
import type { Agent } from "@bindings/Agent";
import type { Capabilities } from "@bindings/Capabilities";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import { api, errorText } from "../api";
import { HeldFiles, MiniFiles, useHeld } from "../attach";
import { ErrorBox, Icon, Vendor, displayName, useWorkGroupMembers, vendorName } from "../components";
import { goesByName } from "../lib/workGroup";
import { prettyModel } from "../lib/models";
import { useCompact } from "../contextusage";
import { useHubData } from "../hub";
import { useNodePlugins } from "../nodes";
import { supportNote } from "../lib/attachments";
// `draft` is this file's word for the text being typed, so the module keeps the plural.
import * as drafts from "../lib/draft";
import { queueHeading } from "../lib/delivery";
import { queueSourceLabel } from "../lib/queueSource";
import { inQueue } from "../lib/conversation";
import { t } from "../lib/i18n";
import { canSteer, composerAction, composerHint, composerPlaceholder } from "../lib/steer";
import { useIsTouch } from "../lib/useInputMode";
import { useIsNarrow } from "../lib/layout";
import { isImeEvent } from "../lib/ime";
import { mentionsFor, useMention } from "../mention";
import { ModelEffortPicks } from "../modelPick";
import { sendMessage } from "../outbox";
import { StateWord } from "../parts";
import type { TranscriptTurn } from "../session";
import { useSlash, type SlashMenuGroup } from "../slash";
import { PlanTasks, usePlanApproval } from "./Run";
import { isKickoff } from "../lib/messageText";
import { refusedTasks } from "../lib/unusable";

const QUEUE_OPEN = "crossagents.queueOpen";

/**
 * "接下来": messages from the orchestrator waiting for their turn, on the composer's top edge.
 * A person's own message never moves here — its row stays in the conversation, which says
 * 排队中 · 原因 on the bubble itself (docs/tasks/DELIVERY-AUDIT.md §2, §8 P0-1). These are shown
 * as they are; the hub owns when they go out.
 */
export function QueuePanel({ agent, agents, queued: waiting, delivery, compact = false }: { agent: Agent; agents: Agent[]; queued: TranscriptTurn[]; delivery: DeliveryStatus; compact?: boolean }) {
  // System notices never wait in 排队 and are not shown at all.
  const queued = waiting.filter(inQueue);
  return <Queue agent={agent} agents={agents} queued={queued} delivery={delivery} compact={compact} />;
}

function Queue({ agent, agents, queued, delivery, compact }: { agent: Agent; agents: Agent[]; queued: TranscriptTurn[]; delivery: DeliveryStatus; compact: boolean }) {
  const [remembered, setRemembered] = useState(() => {
    try {
      return localStorage.getItem(QUEUE_OPEN) !== "0";
    } catch {
      return true;
    }
  });
  // A phone: one line over the composer, opened by a tap and never
  // remembered open, so it does not stand on the conversation every time it is opened.
  const [opened, setOpened] = useState(false);
  const open = compact ? opened : remembered;
  if (!queued.length) return null;

  const toggle = () => {
    if (compact) {
      setOpened(!opened);
      return;
    }
    setRemembered(!remembered);
    try {
      localStorage.setItem(QUEUE_OPEN, remembered ? "0" : "1");
    } catch {
      // Remembered for this page only.
    }
  };
  const firstText = queued[0]?.input ? (isKickoff(queued[0].input) ? "开始新一轮" : queued[0].input.split("\n")[0]) : "";

  return (
    <div className={`queue ${compact ? "queue-compact" : ""}`.trim()}>
      <button className="queue-head" onClick={toggle} aria-expanded={open}>
        <span className="disclosure" aria-hidden="true">
          {open ? "▾" : "▸"}
        </span>
        接下来 · {queued.length}
        {compact && !open ? (
          <span className="queue-peek">{firstText}</span>
        ) : (
          <span className="muted small">{queueHeading(delivery.state, displayName(agent))}</span>
        )}
      </button>
      {open &&
        queued.map((turn) => {
          const label = queueSourceLabel(turn.from, agents);
          return (
            <div key={turn.message_id} className="queue-row">
              {label && (
                <span className="queue-kind" title={`来自${label}`}>
                  {label}
                </span>
              )}
              {!!turn.attachments?.length && <MiniFiles agent={agent.id} files={turn.attachments} />}
              {turn.input && <span className="queue-text">{isKickoff(turn.input) ? "开始新一轮" : turn.input.split("\n")[0]}</span>}
            </div>
          );
        })}
    </div>
  );
}

export function Composer({
  agent,
  capabilities,
  driver,
  delivery,
  cite,
  plans,
  onPlanDone,
  mates,
}: {
  agent: Agent;
  capabilities: Capabilities | null;
  driver: string | null;
  /** The hub's delivery state: the one word on whether a message would wait (P1-4). */
  delivery: DeliveryStatus;
  /** Text to quote into the draft; each new `n` is appended once. */
  cite?: { n: number; text: string };
  plans: RunDetail[];
  onPlanDone: () => void;
  /** Agents @ offers, besides the models. */
  mates: Agent[];
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [deferred, setDeferred] = useState<string[]>([]);
  const [keepNote, setKeepNote] = useState<string>();
  // The draft lives here, not in the conversation: a keystroke re-renders only the composer.
  const [draft, setDraft] = useState("");
  const citedN = useRef(0);
  useEffect(() => {
    if (!cite || cite.n === citedN.current) return;
    citedN.current = cite.n;
    setDraft((prev) => (prev.trim() ? `${prev.trimEnd()}\n\n${cite.text}\n\n` : `${cite.text}\n\n`));
    ref.current?.focus();
  }, [cite]);
  const ref = useRef<HTMLTextAreaElement>(null);
  // A one-person conversation shows no name: the box speaks to the model it runs on.
  const named = goesByName(agent, useWorkGroupMembers());
  const plugins = useNodePlugins(agent.node);
  const mention = useMention(ref, setDraft, mentionsFor(mates, (plugins.data ?? []).filter((p) => p.models.length > 0)));
  const compact = useCompact(agent);
  const agentCommands = useHubData(() => api.agentCommands(agent.id), [agent.id],
    (e) => (e.type === "agent.status_changed" && e.data.id === agent.id) || (e.type === "agent.updated" && e.data.agent.id === agent.id));
  const groups: SlashMenuGroup[] = [
    {
      key: "crossagents",
      label: "CrossAgents 指令",
      commands: [
        {
          key: "compact",
          group: "crossagents",
          name: "compact",
          title: "压缩上下文",
          sub: "把历史压成摘要，腾出上下文",
          blocked: compact.blocked,
          run: () => void compact.compact(),
        },
      ],
    },
    {
      key: "agent",
      label: "agent 自带",
      note: agentCommands.error ? `获取失败：${agentCommands.error}` : agentCommands.data && !agentCommands.data.known ? (agentCommands.data.note ?? "这个驱动不报告自带指令") : undefined,
      commands: agentCommands.error || !agentCommands.data?.known ? [] : agentCommands.data.commands
        .filter((c) => c.name.toLowerCase() !== "compact")
        .map((c) => ({ key: `agent/${c.name}`, group: "agent", name: c.name, title: c.description ?? "", kind: c.kind })),
    },
  ];
  const slash = useSlash(ref, setDraft, groups);
  const running = delivery.state === "turn";
  const waiting = delivery.state !== "idle";
  const canInterrupt = running && capabilities?.interrupt !== false;
  const steer = canSteer(capabilities);
  const plan = plans.find((d) => !deferred.includes(d.run.id));
  const support = capabilities?.attachments ?? null;
  const files = useHeld(setError, support, driver);
  const note = supportNote(support, driver);
  const touch = useIsTouch();
  const narrow = useIsNarrow();
  // A phone: one line, the input and send, until the person starts on a
  // message; model, reasoning and attach come with focus or a draft. A tap on those keeps it
  // open: a blur right after a press inside the composer is that press, not leaving it.
  const [focused, setFocused] = useState(false);
  const pressedInside = useRef(0);

  useAutoHeight(ref, 240, [draft, plan]);

  useEffect(() => {
    if (!touch && !plan) ref.current?.focus();
  }, [agent.id, plan, touch]);

  // Leaving the conversation unmounts the composer, so what was typed and attached is kept
  // under this agent's own key and comes back when you return (lib/draft.ts). Restored once
  // per conversation: a later render must not overwrite what is being typed now.
  const restored = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (restored.current === agent.id) return;
    restored.current = agent.id;
    const kept = drafts.read({ kind: "session", agent: agent.id });
    if (!kept) return;
    setDraft(kept.text);
    if (kept.held.length) files.restore(kept.held);
  }, [agent.id]);

  useEffect(() => {
    if (restored.current !== agent.id) return;
    const timer = setTimeout(() => {
      const out = drafts.write({ kind: "session", agent: agent.id }, { text: draft, title: "", held: files.held });
      setKeepNote(!out.kept && files.held.length ? t("draft.notKept") : out.dropped ? t("draft.filesTooBig", { n: out.dropped }) : undefined);
    }, 400);
    return () => clearTimeout(timer);
  }, [draft, files.held, agent.id]);

  /** `queue`: behind the running turn. `now`: interrupt it and send this. `steer`: into it. */
  async function send(mode: "queue" | "now" | "steer" = "queue") {
    const text = draft.trim();
    const held = files.held;
    if ((!text && !held.length) || busy) return;
    // `/model <query>` switches this session's model from the composer without sending a turn.
    const slashModel = !held.length && agent.plugin !== "external" ? /^\/model\s+(.+)$/i.exec(text) : null;
    if (slashModel) {
      const q = slashModel[1].trim().toLowerCase();
      setBusy(true);
      setError(undefined);
      try {
        const offeredPlugins = plugins.data ?? (await api.listPlugins(agent.node ?? undefined)).plugins;
        const models = offeredPlugins.find((p) => p.name === agent.plugin)?.models ?? [];
        const hit = models.find((m) => m.toLowerCase().includes(q));
        if (!hit) {
          setError(`当前驱动（${agent.plugin}）找不到匹配「${q}」的模型`);
          return;
        }
        await api.setModel(agent.id, hit);
        setDraft("");
        drafts.forget({ kind: "session", agent: agent.id });
      } catch (err) {
        setError(errorText(err));
      } finally {
        setBusy(false);
      }
      return;
    }
    setBusy(true);
    setError(undefined);
    // Shown at once (outbox.ts); a failure puts the text and files back here.
    setDraft("");
    files.clear();
    drafts.forget({ kind: "session", agent: agent.id });
    setKeepNote(undefined);
    try {
      const attachments = held.map(({ name, mime, data }) => ({ name, mime, data }));
      // A failure stays on this message's own row with a retry (P0-1, P2-6): the row keeps the
      // text and files, so nothing is put back in the composer and nothing is lost.
      await sendMessage(agent.id, text, { now: mode === "now", steer: mode === "steer", attachments });
    } catch {
      // Said on the row (outbox.ts), in the person's words.
    } finally {
      setBusy(false);
    }
  }

  async function interrupt() {
    try {
      await api.cancelAgent(agent.id);
    } catch (err) {
      setError(errorText(err));
    }
  }

  function onKey(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (isImeEvent(e)) return;
    if (e.key === "Escape") {
      if (canInterrupt) {
        e.preventDefault();
        void interrupt();
      }
      return;
    }
    const action = composerAction({ key: e.key, ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey, busy: waiting, steer });
    if (!action) return;
    e.preventDefault();
    // A driver that cannot steer answers Ctrl+Enter with "queue" (lib/steer.ts).
    void send(action === "interrupt-send" ? "now" : action === "steer" ? "steer" : "queue");
  }

  const collapsed = narrow && touch && !focused && !draft.trim() && !files.held.length;

  if (plan) {
    return <PlanDock key={plan.run.id} run={plan.run} onDone={onPlanDone} onReply={() => setDeferred([...deferred, plan.run.id])} />;
  }

  return (
    <div className="composer-wrap">
      {error && <ErrorBox error={error} />}
      {compact.error && <ErrorBox error={compact.error} />}
      {plans.length > 0 && (
        <button className="dock-recall" onClick={() => setDeferred([])}>
          <span className="disclosure" aria-hidden="true">
            ▴
          </span>
          Plan 待审批 · {plans[0].run.plan.length} 个任务 · 展开审批
        </button>
      )}
      <div
        className={`composer ${collapsed ? "composer-collapsed" : ""}`.trim()}
        onDrop={files.onDrop}
        onDragOver={files.onDragOver}
        onPointerDown={() => (pressedInside.current = Date.now())}
        onFocus={() => setFocused(true)}
        onBlur={(e) => {
          if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
          const box = e.currentTarget;
          // Let a press inside finish first (iOS does not focus a tapped button).
          window.setTimeout(() => {
            if (Date.now() - pressedInside.current < 400 || box.contains(document.activeElement)) return;
            setFocused(false);
          }, 200);
        }}
      >
        {slash.menu}
        {mention.menu}
        <HeldFiles files={files.held} onRemove={files.remove} />
        {keepNote && <div className="small dim">{keepNote}</div>}
        <textarea
          {...slash.textarea}
          onPaste={files.onPaste}
          ref={ref}
          rows={1}
          value={draft}
          onChange={(e) => {
            setDraft(e.target.value);
            slash.sync();
            mention.sync();
          }}
          onClick={() => {
            slash.sync();
            mention.sync();
          }}
          onKeyDown={(e) => slash.onKeyDown(e) || mention.onKeyDown(e) || onKey(e)}
          placeholder={composerPlaceholder({ name: named ? displayName(agent) : agent.model ? prettyModel(agent.model) : vendorName(agent.plugin), state: delivery.state, steer, platform: shortcutPlatform, touch })}
        />
        <div className="bar">
          <div className="composer-bar-chips">
            {agent.plugin === "external" ? (
              <span className="chip">
                <Vendor plugin={agent.plugin} model={agent.model} />
              </span>
            ) : (
              <ModelEffortPicks agent={agent} />
            )}
          </div>
          <div className="composer-bar-actions">
            {agent.plugin !== "external" && files.picker}
            {/* One button: stop while it works and nothing is typed, else send (which queues). */}
            {canInterrupt && !draft.trim() && !files.held.length ? (
              <button className="primary send" onClick={interrupt} title="中断本轮（Esc）" aria-label="中断本轮">
                <Icon name="stop" size={14} />
              </button>
            ) : (
              <button className="primary send" disabled={busy || (!draft.trim() && !files.held.length)} onClick={() => send()} aria-label="发送">
                <Icon name="send" size={16} />
              </button>
            )}
          </div>
        </div>
      </div>
      {(() => {
        // A phone says only what is wrong or under way (a note, 压缩中): how sending queues is
        // already the placeholder's line.
        const hintText = compact.busy
          ? "压缩中…"
          : narrow && touch
            ? ""
            : composerHint({ state: delivery.state, steer, interrupt: canInterrupt, platform: shortcutPlatform, touch });
        if (!note && !hintText) return null;
        return (
          <div className="composer-hint">
            {note && <span>{note}{hintText ? "。" : ""}</span>}
            {hintText}
          </div>
        );
      })()}
    </div>
  );
}

/**
 * A plan waiting for approval, docked where the composer is (the draft is kept). Keys: 1
 * approve, 2 reject with a reason, 3 or Esc reply to the planner first.
 */
function PlanDock({ run, onDone, onReply }: { run: Run; onDone: () => void; onReply: () => void }) {
  const [rejecting, setRejecting] = useState(false);
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const ref = useRef<HTMLDivElement>(null);
  const choices = usePlanApproval(run, busy);

  useEffect(() => ref.current?.focus(), []);

  async function act(action: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await action();
      onDone();
    } catch (err) {
      // A task the hub will not hand out says why on its own row (usePlanApproval refuses);
      // anything else is about the run as a whole.
      const text = errorText(err);
      if (!Object.keys(refusedTasks(text, run.plan.map((t) => t.key))).length) setError(text);
    } finally {
      setBusy(false);
    }
  }
  const approve = () => choices.ready && act(choices.approve);

  function onKey(e: KeyboardEvent<HTMLDivElement>) {
    if (rejecting || busy || e.target !== e.currentTarget) return;
    if (e.key === "1") approve();
    else if (e.key === "2") setRejecting(true);
    else if (e.key === "3" || e.key === "Escape") onReply();
    else return;
    e.preventDefault();
  }

  return (
    <div className="composer-wrap">
      <div className="plan-dock" tabIndex={-1} ref={ref} onKeyDown={onKey} role="dialog" aria-label="计划待批准">
        <header>
          <StateWord state={{ glyph: "○", word: "计划待批准", tone: "warn", bucket: "needs_you", live: false }} />
          <span className="muted small">{run.plan.length} 个任务</span>
          <span className="spacer" />
          <a className="small" href={`#/runs/${run.id}`}>
            {run.title}
          </a>
        </header>
        <div className="plan-dock-body">
          <PlanTasks run={run} pick={choices.pick} />
          {run.note && <div className="small muted plan-dock-note">上次驳回：{run.note}</div>}
        </div>
        <footer>
          {rejecting ? (
            <>
              <textarea rows={2} autoFocus placeholder="驳回理由（必填），会转给 Leader" value={reason} onChange={(e) => setReason(e.target.value)} />
              <button className="danger" disabled={busy || !reason.trim()} onClick={() => act(() => api.rejectRun(run.id, { reason: reason.trim() }))}>
                驳回
              </button>
              <button className="ghost" onClick={() => setRejecting(false)}>
                取消
              </button>
            </>
          ) : (
            <>
              <button className="primary" disabled={busy || !choices.ready} onClick={approve}>
                <kbd>1</kbd> 批准并开工
              </button>
              <button disabled={busy} onClick={() => setRejecting(true)}>
                <kbd>2</kbd> 驳回并说明
              </button>
              <button className="ghost" onClick={onReply}>
                <kbd>3</kbd> 先回复 Leader
              </button>
            </>
          )}
        </footer>
        {error && <ErrorBox error={error} />}
      </div>
    </div>
  );
}
