import { useEffect, useMemo, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { Event as HubEvent } from "@bindings/Event";
import type { TurnDiffResponse } from "@bindings/TurnDiffResponse";
import { api, errorText } from "../../api";
import { useAgents } from "../../state/agents";
import { ChangeStat, DiffView } from "../../ui/DiffView";
import { useEventLog } from "../../state/eventlog";
import { activeTurnDiffState, parseDiff, turnDiffKey } from "../../lib/diff";
import { displayName } from "../../lib/text";
import { clock, full } from "../../lib/time";
import { turnsOf } from "../../lib/transcriptFold";
import type { Target } from "../../state/paneTypes";
import { useSession, type TranscriptTurn } from "../../state/session";
import { ErrorBox } from "../../ui";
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

type Numbered = { turn: TranscriptTurn; n: number };

/** One turn's diff at a time; the picker lists the turns that changed files. */
export function ChangesPane({ agent, target }: { agent: string; target: Target | null }) {
  const { transcript, error } = useSession(agent);
  const [picked, setPicked] = useState<string>();
  const numbered: Numbered[] = turnsOf(transcript).filter((t) => !!t.started_at).map((turn, i) => ({ turn, n: i + 1 }));
  const changed = numbered.filter((x) => x.turn.diff);
  // A turn opened on purpose, else the one picked here, else the latest.
  useEffect(() => setPicked(undefined), [target?.turn]);
  const chosen = changed.find((x) => x.turn.message_id === (picked ?? target?.turn)) ?? changed[changed.length - 1];
  const at = chosen ? changed.indexOf(chosen) : -1;

  if (!transcript) return error ? <ErrorBox error={error} /> : <Blank text="加载中…" />;
  if (!chosen) return <Blank text={`${displayName(transcript.agent)} 还没有改过文件。只读的轮次不显示在这里。`} />;
  const stat = chosen.turn.diff!;
  return (
    <div className={s.changesPane}>
      <div className={s.turnPicker}>
        <Whose agent={transcript.agent} />
        <button className="ghost icon" disabled={at <= 0} onClick={() => setPicked(changed[at - 1].turn.message_id)} aria-label="上一轮">
          ‹
        </button>
        <select value={chosen.turn.message_id} onChange={(e) => setPicked(e.target.value)} aria-label="选择轮次">
          {changed.map((x) => (
            <option key={x.turn.message_id} value={x.turn.message_id}>
              第 {x.n} 轮 · {clock(x.turn.completed_at ?? x.turn.started_at!)} · {x.turn.diff!.files.length} 个文件 +{x.turn.diff!.added} −{x.turn.diff!.removed}
            </option>
          ))}
        </select>
        <button className="ghost icon" disabled={at >= changed.length - 1} onClick={() => setPicked(changed[at + 1].turn.message_id)} aria-label="下一轮">
          ›
        </button>
      </div>
      <div className={`${s.turnFiles} small muted`}>
        {stat.files.length} 个文件 <ChangeStat files={[stat]} />
        {stat.source === "hub" && <span title="驱动没有报告改动，由 hub 比较本轮前后的工作区得出"> · hub 算出</span>}
      </div>
      <TurnDiff agent={agent} turn={chosen.turn} file={target?.turn === chosen.turn.message_id ? target.file : undefined} />
    </div>
  );
}

/** Fetches a turn's diff; again when its stat changes (the turn is still running). */
function TurnDiff({ agent, turn, file }: { agent: string; turn: TranscriptTurn; file?: string }) {
  const [state, setState] = useState<{ key: string; data?: TurnDiffResponse; error?: string }>();
  const key = turnDiffKey(turn.message_id, turn.diff!);
  useEffect(() => {
    let live = true;
    api.turnDiff(agent, turn.message_id).then(
      (data) => live && setState({ key, data }),
      (err) => live && setState({ key, error: errorText(err) }),
    );
    return () => {
      live = false;
    };
  }, [agent, key]);
  const current = activeTurnDiffState(state, key);
  const files = useMemo(() => (current?.data ? parseDiff(current.data.diff) : []), [current?.data]);
  if (current?.error) return <ErrorBox error={current.error} />;
  if (!current?.data) return <Blank text="加载改动…" />;
  return <DiffView files={files} focus={file} />;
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
