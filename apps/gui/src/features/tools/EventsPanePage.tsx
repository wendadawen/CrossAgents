import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { Event as HubEvent } from "@bindings/Event";
import { useAgents } from "../../state/agents";
import { useEventLog } from "../../state/eventlog";
import { displayName } from "../../lib/text";
import { full } from "../../lib/time";
import { Avatar } from "../../ui/Avatar";
import s from "./Tools.module.css";

function Blank({ text }: { text: string }) {
  return <p className="muted small tool-blank">{text}</p>;
}

/** Who the pane shows, when it is not the conversation in front. */
function Whose({ agent }: { agent?: Agent }) {
  if (!agent) return null;
  return (
    <span className={s.toolWhose}>
      <Avatar agent={agent} size={16} />
      {displayName(agent)}
    </span>
  );
}

/** The agent's raw events since the page loaded, newest first, with a filter. */
export function EventsPane({ agent }: { agent: string }) {
  const agents = useAgents();
  const who = agents.data?.find((a) => a.id === agent);
  const events = useEventLog(who?.id);
  const [filter, setFilter] = useState("");
  const [open, setOpen] = useState<number>();
  const f = filter.trim().toLowerCase();
  const shown = events.filter((e) => !f || e.type.includes(f) || JSON.stringify(e).toLowerCase().includes(f)).slice(-300).reverse();
  return (
    <div className={s.eventsPane}>
      <div className={s.eventsFilter}>
        <Whose agent={who} />
        <input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="过滤：类型或内容，如 tool_call" aria-label="过滤事件" />
      </div>
      {!events.length && <Blank text="打开页面以来还没有这个会话的事件。" />}
      <div className={s.eventsList}>
        {shown.map((e) => (
          <div key={e.seq} className={`${s.ev} ${open === e.seq ? s.open : ""}`}>
            <button className={s.evLine} onClick={() => setOpen(open === e.seq ? undefined : e.seq)} title={full(e.ts)}>
              <span className={s.evSeq}>{e.seq}</span>
              <span className={s.evType}>{e.type}</span>
              <span className={s.evSum}>{summary(e)}</span>
            </button>
            {open === e.seq && <pre className={s.evJson}>{JSON.stringify(e, null, 2)}</pre>}
          </div>
        ))}
      </div>
    </div>
  );
}

function summary(e: HubEvent): string {
  const d = (e as { data?: Record<string, unknown> }).data ?? {};
  const pick = ["title", "text", "status", "to", "message", "stop_reason", "stream"].map((k) => d[k]).find((v) => typeof v === "string") as string | undefined;
  return (pick ?? "").replace(/\s+/g, " ").slice(0, 80);
}
