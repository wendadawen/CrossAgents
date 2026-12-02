import { useEffect, useMemo, useState } from "react";
import type { BackgroundReminder } from "@bindings/BackgroundReminder";
import type { BackgroundResponse } from "@bindings/BackgroundResponse";
import type { Event as HubEvent } from "@bindings/Event";
import { api, errorText } from "../../api";
import { useAgents } from "../../state/agents";
import { onHubEvent } from "../../hubEvents";
import { useHubData } from "../../state/hub";
import { countdown, elapsed, watchOn, withoutReminder } from "../../lib/background";
import { runHash } from "../../lib/routes";
import { sessionHref } from "../../lib/text";
import { clock, full } from "../../lib/time";
import { useRunTree } from "../../state/runTree";
import { ErrorBox } from "../../ui";
import { scopedBackground } from "./backgroundScope";

/** Events after which the board is read again: what may add, end or rename one of its items. */
const backgroundRelevant = (e: HubEvent) =>
  e.type === "reminder.fired" ||
  e.type === "watch.triggered" ||
  e.type === "task.status_changed" ||
  e.type === "task.checked" ||
  e.type === "run.status_changed" ||
  e.type === "run.deleted" ||
  e.type === "agent.created" ||
  e.type === "agent.updated" ||
  e.type === "agent.removed";

/** A clock that ticks every second while the tab shows, for the countdowns. */
function useNow(): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = setInterval(() => setNow(new Date()), 1000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

/**
 * What the hub keeps going behind the conversations: the agents' reminders, their watches and
 * the tasks being verified. What concerns the followed conversation or the routed run comes first;
 * the rest is folded. Agents set these with their own tools; here a reminder can only be cancelled.
 */
export function BackgroundPane({ follow, routeRun }: { follow?: string; routeRun?: string }) {
  const agents = useAgents();
  const runTree = useRunTree();
  const runHref = (runId: string, taskId?: string) => {
    const run = runTree.data?.find((d) => d.run.id === runId)?.run;
    return run ? runHash(run, taskId) : undefined;
  };
  const agentId = agents.data?.find((a) => follow && a.id === follow)?.id;
  const loaded = useHubData(() => api.background(), [], backgroundRelevant);
  // Reminders gone here before the board is read again: fired (the event) or cancelled from here.
  const [gone, setGone] = useState<Set<string>>(() => new Set());
  const [failed, setFailed] = useState<string>();
  const now = useNow();
  useEffect(
    () =>
      onHubEvent((e) => {
        if (e.type === "reminder.fired") setGone((g) => new Set(g).add(e.data.reminder_id));
      }),
    [],
  );
  const bg = useMemo<BackgroundResponse | undefined>(() => {
    if (!loaded.data) return undefined;
    let out = loaded.data;
    for (const id of gone) out = withoutReminder(out, id);
    return out;
  }, [loaded.data, gone]);
  const scoped = useMemo(() => (bg ? scopedBackground(bg, { agent: agentId, run: agentId ? undefined : routeRun }) : undefined), [bg, agentId, routeRun]);

  const cancel = (r: BackgroundReminder) => {
    setFailed(undefined);
    setGone((g) => new Set(g).add(r.reminder.id));
    api.cancelReminder(r.reminder.id).then(
      () => loaded.reload(),
      (err) => {
        // Already gone in the hub (fired or cancelled meanwhile): that is what was wanted.
        if ((err as { status?: number }).status === 404) return loaded.reload();
        setGone((g) => {
          const next = new Set(g);
          next.delete(r.reminder.id);
          return next;
        });
        setFailed(`没能取消提醒：${errorText(err)}`);
      },
    );
  };

  if (!scoped) return loaded.error ? <ErrorBox error={loaded.error} /> : <p className="muted small tool-blank">加载中…</p>;
  const total = scoped.reminders.length + scoped.watches.length + scoped.verifying.length;
  return (
    <div className="bg-pane">
      {failed && <ErrorBox error={failed} />}
      {total ? <BgSections board={scoped} now={now} runHref={runHref} onCancel={cancel} /> : <p className="muted small tool-blank">没有后台任务</p>}
    </div>
  );
}

function BgSections({
  board,
  now,
  runHref,
  onCancel,
}: {
  board: BackgroundResponse;
  now: Date;
  runHref: (runId: string, taskId?: string) => string | undefined;
  onCancel: (r: BackgroundReminder) => void;
}) {
  const { reminders, watches, verifying } = board;
  return (
    <>
      {reminders.length > 0 && (
        <section className="bg-section">
          <h4>提醒 · {reminders.length}</h4>
          {reminders.map((r) => {
            const task = r.task_key ?? r.reminder.task;
            const href = r.run_id ? runHref(r.run_id) : undefined;
            return (
              <div key={r.reminder.id} className="bg-item">
                <div className="bg-line">
                  <a href={sessionHref(r.reminder.owner)} className="bg-who">
                    {r.owner_name}
                  </a>
                  <span className="bg-when" title={full(r.reminder.due_at)}>
                    {clock(r.reminder.due_at, now)} · {countdown(r.reminder.due_at, now)}
                  </span>
                  <button className="ghost small bg-cancel" onClick={() => onCancel(r)} title="取消这个提醒，它不会再叫醒 agent">
                    取消
                  </button>
                </div>
                {r.reminder.note && <div className="bg-note">{r.reminder.note}</div>}
                {task && (
                  <div className="bg-meta small muted">
                    关联任务 {href ? <a href={href}>#{task}</a> : <span>#{task}</span>}
                    {r.reminder.only_if_open && " · 任务结束就不再提醒"}
                  </div>
                )}
              </div>
            );
          })}
        </section>
      )}
      {watches.length > 0 && (
        <section className="bg-section">
          <h4>关注 · {watches.length}</h4>
          {watches.map((w) => {
            const href = w.run_id ? runHref(w.run_id) : undefined;
            return (
              <div key={w.watch.id} className="bg-item">
                <div className="bg-line">
                  <a href={sessionHref(w.watch.owner)} className="bg-who">
                    {w.owner_name}
                  </a>
                  <span className="muted">在看</span>
                  {w.watch.target.kind === "agent" ? (
                    <a href={sessionHref(w.watch.target.agent_id)}>{w.target_name}</a>
                  ) : href ? (
                    <a href={href}>{w.target_name}</a>
                  ) : (
                    <span>{w.target_name}</span>
                  )}
                </div>
                <div className="bg-meta small muted" title={full(w.watch.created_at)}>
                  关注：{watchOn(w.watch.on)} · {clock(w.watch.created_at, now)} 起
                </div>
              </div>
            );
          })}
        </section>
      )}
      {verifying.length > 0 && (
        <section className="bg-section">
          <h4>验收中 · {verifying.length}</h4>
          {verifying.map((v) => {
            const href = runHref(v.run_id, v.task_id);
            return (
              <div key={v.task_id} className="bg-item">
                <div className="bg-line">
                  {href ? (
                    <a href={href} className="bg-who">
                      #{v.key}
                    </a>
                  ) : (
                    <span className="bg-who">#{v.key}</span>
                  )}
                  <span className="bg-title">{v.title}</span>
                  <span className="bg-when" title={full(v.since)}>
                    已跑 {elapsed(v.since, now)}
                  </span>
                </div>
                <div className="bg-meta small muted">
                  {v.run_title}
                  {v.assignee_name && " · "}
                  {v.assignee_name && (v.assignee ? <a href={sessionHref(v.assignee)}>{v.assignee_name}</a> : v.assignee_name)}
                  {` · ${v.checks} 项检查`}
                </div>
              </div>
            );
          })}
        </section>
      )}
    </>
  );
}
