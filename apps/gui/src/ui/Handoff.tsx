// Handoff cards: each time a task changed hands — its
// first worker, 改派, 额度改派, 升级 — what went with it. Shown as a task's chain of hands on the
// run page and as an orchestration line in the lead's conversation; both open the same card.

import { useEffect, useRef, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { HandoffKind } from "@bindings/HandoffKind";
import type { HandoffOutcome } from "@bindings/HandoffOutcome";
import { DetailDisclosure } from "./DetailDisclosure";
import { Avatar } from "./Avatar";
import { List } from ".";
import { Prose } from "./Prose";
import { displayName, firstSentence } from "../lib/text";
import { full as time } from "../lib/time";
import { clock } from "../lib/time";
import rw from "./RunWidgets.module.css";

export const KIND_LABEL: Record<HandoffKind, string> = {
  assign: "派活",
  reassign: "改派",
  reroute: "额度改派",
};

const KIND_TONE: Record<HandoffKind, string> = { assign: "", reassign: "accent", reroute: "warn" };

/** How an execution ended. */
export const OUTCOME_LABEL: Record<HandoffOutcome, string> = {
  delivered: "交付",
  reworked: "被打回",
  reassigned: "被改派",
  interrupted: "被人打断",
  failed: "失败",
  cancelled: "取消",
};

export const OUTCOME_TONE: Record<HandoffOutcome, string> = {
  delivered: "ok",
  reworked: "warn",
  reassigned: "",
  interrupted: "warn",
  failed: "danger",
  cancelled: "",
};

/** 新一段: the teammate took the task in a new segment, a clean context; 接着聊: in the conversation it had. */
export const freshLabel = (h: Handoff) => (h.fresh ? "新一段" : "接着聊");

/** How this hand went: its outcome, or 进行中. */
export function OutcomeChip({ handoff: h }: { handoff: Handoff }) {
  return h.outcome ? <span className={`chip ${OUTCOME_TONE[h.outcome]}`}>{OUTCOME_LABEL[h.outcome]}</span> : <span className="chip accent">进行中</span>;
}

const tokens = (n: number) => (n >= 1000 ? `${(n / 1000).toFixed(n >= 10_000 ? 0 : 1)}k` : String(n));

/** The teammate an id on a card stands for (worker clones are gone once a task ends). */
function teammate(agents: Agent[] | undefined, id: string | null | undefined): Agent | undefined {
  return id ? agents?.find((a) => a.id === id) : undefined;
}

function Who({ id, name, agents }: { id: string | null | undefined; name: string | null; agents?: Agent[] }) {
  const agent = teammate(agents, id);
  return (
    <span className={rw.handWho}>
      {agent && <Avatar agent={agent} size={16} />}
      {agent ? displayName(agent) : (name ?? "?")}
    </span>
  );
}

/** The card: from → to, why, the files, the last word, decisions, open questions, context. */
export function HandoffCard({ handoff: h, agents }: { handoff: Handoff; agents?: Agent[] }) {
  const first = h.kind === "assign";
  return (
    <div className={`${rw.tcBody} ${rw.handCard}`}>
      <div className={rw.handRoute}>
        <Who id={h.from} name={h.from_name} agents={agents} />
        <span className="muted">→</span>
        <Who id={h.to} name={h.to_name} agents={agents} />
        <span className={`chip ${KIND_TONE[h.kind]}`}>{KIND_LABEL[h.kind]}</span>
        <span className="chip" title={h.fresh ? "在队员身上开新的一段，上下文是干净的" : "接着队员现在的对话做，带着原来的上下文"}>
          {freshLabel(h)}
        </span>
        <OutcomeChip handoff={h} />
        <span className="spacer" />
        <span className="muted small" title={time(h.at)}>
          {clock(h.at)}
        </span>
      </div>
      {h.reason && (
        <section className={`${rw.tcSection} ${h.kind === "reroute" ? rw.warn : ""}`}>
          <h4>为什么换手</h4>
          {h.reason.length <= 60 && h.reason === firstSentence(h.reason)
            ? <div className="small">{h.reason}</div>
            : <DetailDisclosure summary="查看原因" detail={h.reason} />}
        </section>
      )}
      <section className={rw.tcSection}>
        <h4>{first ? "允许修改的文件" : "已经改了的文件"}</h4>
        <List items={h.files} empty={first ? "不限" : "没有看到改动"} />
      </section>
      {h.summary && (
        <section className={rw.tcSection}>
          <h4>上一位最后说的</h4>
          <Prose text={h.summary} />
        </section>
      )}
      {h.decisions.length > 0 && (
        <section className={rw.tcSection}>
          <h4>做过的决定</h4>
          <ul className={`${rw.plain} ${rw.handList}`}>
            {h.decisions.map((d, i) => (
              <li key={i}>{d}</li>
            ))}
          </ul>
        </section>
      )}
      {h.open_questions.length > 0 && (
        <section className={`${rw.tcSection} ${rw.warn}`}>
          <h4>没回答的问题</h4>
          <ul className={`${rw.plain} ${rw.handList}`}>
            {h.open_questions.map((q, i) => (
              <li key={i}>{q}</li>
            ))}
          </ul>
        </section>
      )}
      {!first && (
        <div className="small muted">
          交接时上下文 {h.context_tokens !== null ? `${tokens(h.context_tokens)} tokens` : "未知"}
        </div>
      )}
    </div>
  );
}

/**
 * A task's hands in turn — `Ada → Rex 派活 → Mia 额度改派` — each step opening its card. Nothing
 * when the task has not started.
 */
export function HandoffChain({ handoffs, agents, open: initial }: { handoffs: Handoff[]; agents?: Agent[]; open?: string }) {
  const [open, setOpen] = useState<string | undefined>(initial);
  if (!handoffs.length) return null;
  const shown = handoffs.find((h) => h.id === open);
  return (
    <div className={rw.handChain}>
      <div className={rw.handSteps}>
        <Who id={handoffs[0].from} name={handoffs[0].from_name} agents={agents} />
        {handoffs.map((h) => (
          <span key={h.id} className={rw.handStep}>
            <span className="muted" aria-hidden="true">
              →
            </span>
            <button
              className={`chip ${KIND_TONE[h.kind]} ${open === h.id ? "active" : ""}`}
              onClick={() => setOpen(open === h.id ? undefined : h.id)}
              aria-expanded={open === h.id}
              title={KIND_LABEL[h.kind]}
            >
              {teammate(agents, h.to) ? displayName(teammate(agents, h.to)!) : h.to_name}
              <span className={rw.handKind}>{KIND_LABEL[h.kind]}</span>
            </button>
          </span>
        ))}
      </div>
      {shown && (
        <div className={`${rw.taskCard} ${rw.open}`}>
          <HandoffCard handoff={shown} agents={agents} />
        </div>
      )}
    </div>
  );
}

/** `↙ 编排 · #a 交接 Rex → Mia 额度改派  why ›` in the lead's conversation; opens the card. */
export function HandoffLine({ handoff: h, agents }: { handoff: Handoff; agents?: Agent[] }) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  // A line near the bottom of the conversation opens below the fold: bring the card into view.
  useEffect(() => {
    if (open) ref.current?.scrollIntoView({ block: "nearest" });
  }, [open]);
  return (
    <div ref={ref} className={`${rw.peer} ${open ? rw.open : ""}`} data-handoff={h.id}>
      <button className={rw.peerLine} onClick={() => setOpen(!open)} aria-expanded={open}>
        <span className={rw.peerArrow} aria-hidden="true">
          ↙
        </span>
        <span className={rw.peerFrom}>编排</span>
        <span className={rw.peerTask}>
          <code>#{h.task_key}</code>
          <span>交接</span>
        </span>
        <span className={rw.peerFrom}>
          <Who id={h.from} name={h.from_name} agents={agents} /> → <Who id={h.to} name={h.to_name} agents={agents} />
        </span>
        <span className={`chip ${KIND_TONE[h.kind]}`}>{KIND_LABEL[h.kind]}</span>
        <span className={rw.peerPreview}>{h.reason ?? (h.files.length ? h.files.join(" · ") : "")}</span>
        <span className="disclosure" aria-hidden="true">
          {open ? "▾" : "▸"}
        </span>
      </button>
      {open && (
        <div className={`peer-body ${rw.peerBody}`}>
          <div className={`${rw.taskCard} ${rw.open}`}>
            <HandoffCard handoff={h} agents={agents} />
          </div>
        </div>
      )}
    </div>
  );
}
