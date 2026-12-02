// What agents put in front of the person: questions to answer right
// here, notices to read, and answers that were defaults because nobody answered in time.

import { useEffect, useLayoutEffect, useRef, useState, type FormEvent } from "react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import { api, errorText } from "../../api";
import { Avatar } from "../../ui/Avatar";
import { ErrorBox } from "../../ui";
import { displayName, sessionHref } from "../../lib/text";
import { useSharedQuestions } from "../../state/hub";
import { remaining } from "../../lib/policy";
import { questionsFrom } from "../../lib/conversation";
import { pending } from "../../lib/questionRoute";
import { navigate } from "../../state/router";

/** Cards shown before the rest go behind "还有 N 个". */
const FIT = 3;

export function useQuestions() {
  return useSharedQuestions();
}

export { pending };

/**
 * What waits for the person. `from` narrows it to one agent's own items: a conversation shows
 * only what its agent asked, never another session's questions (lib/conversation.ts).
 */
export function QuestionCards({ agents, from }: { agents: Agent[]; from?: string }) {
  const questions = useQuestions();
  const [all, setAll] = useState(false);
  const items = questionsFrom(pending(questions.data?.items ?? []), from);
  if (!items.length) return null;
  const shown = all ? items : items.slice(0, FIT);
  return (
    <div className="asks" role="region" aria-label="等你回答">
      {shown.map((item) => (
        <AskCard key={item.id} item={item} agent={agents.find((a) => a.id === item.from)} own={from !== undefined} />
      ))}
      {items.length > shown.length && (
        <button className="tools-more" onClick={() => setAll(true)}>
          还有 {items.length - shown.length} 个
        </button>
      )}
    </div>
  );
}

/** `own`: shown in the asking agent's own conversation, where its name would only repeat the header. */
function AskCard({ item, agent, own = false }: { item: HumanItem; agent?: Agent; own?: boolean }) {
  const [text, setText] = useState("");
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [changing, setChanging] = useState(false);
  const [, tick] = useState(0);
  useEffect(() => {
    if (!item.timeout_at || item.status !== "open") return;
    const timer = setInterval(() => tick((n) => n + 1), 30_000);
    return () => clearInterval(timer);
  }, [item.timeout_at, item.status]);

  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await action();
      setText("");
      setChanging(false);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }
  const answer = (value: string) =>
    run(async () => {
      const done = await api.answer(item.id, value);
      // A Work the person just started: go where it happens.
      if (done.action === "work" && done.run_id) {
        const detail = await api.getRun(done.run_id).catch(() => null);
        if (detail?.run.work_id) navigate("work", detail.run.work_id, detail.run.id);
        else if (detail?.run.planner) navigate("s", detail.run.planner);
      }
    });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (text.trim()) void answer(text.trim());
  };
  const who = own ? null : agent ? (
    <a className="ask-who" href={sessionHref(agent)}>
      <Avatar agent={agent} size={18} />
      {displayName(agent)}
    </a>
  ) : (
    <span className="ask-who">agent</span>
  );

  if (item.kind === "notice") {
    return (
      <div className="ask ask-notice">
        <div className="ask-head">
          {who}
          <span className="muted small">告诉你</span>
          <div className="spacer" />
          <button className="ghost small" disabled={busy} onClick={() => run(() => api.dismiss(item.id))}>
            知道了
          </button>
        </div>
        <NoticeText text={item.text} />
        <ErrorBox error={error} />
      </div>
    );
  }

  if (item.status === "defaulted" && !changing) {
    return (
      <div className="ask defaulted">
        <div className="ask-head">
          {who}
          <span className="chip warn tiny">没等到回答，已按默认「{item.answer}」</span>
          <div className="spacer" />
          <button className="ghost small" onClick={() => setChanging(true)}>
            改答
          </button>
        </div>
        <div className="ask-text muted">{item.text}</div>
      </div>
    );
  }

  return (
    <form className={`ask `} onSubmit={submit}>
      <div className="ask-head">
        {who}
        <span className="muted small">{item.action === "approval" ? "等你批准" : item.action === "work" ? "想在独立分支上动手" : "问你"}</span>
        <div className="spacer" />
        {item.timeout_at && item.status === "open" && (
          <span className="muted small" title={new Date(item.timeout_at).toLocaleString()}>
            {remaining(item.timeout_at)}按默认「{item.default}」
          </span>
        )}
      </div>
      {item.action === "approval" ? <ApprovalText text={item.text} /> : <div className="ask-text">{item.text}</div>}
      {item.detail && (
        <details className="ask-detail">
          <summary className="small muted">任务说明</summary>
          <div className="pre small">{item.detail}</div>
        </details>
      )}
      {item.options.length > 0 && (
        <div className="ask-options">
          {item.options.map((o) => (
            <button key={o} type="button" disabled={busy} className={o === item.default ? "default" : ""} onClick={() => answer(o)}>
              {o}
            </button>
          ))}
        </div>
      )}
      {!item.action && (
        <div className="ask-reply">
          <input value={text} onChange={(e) => setText(e.target.value)} placeholder={item.options.length ? "或者写你自己的回答…" : "你的回答…"} />
          <button type="submit" className="primary small" disabled={busy || !text.trim()}>
            回答
          </button>
        </div>
      )}
      <ErrorBox error={error} />
    </form>
  );
}

/**
 * A notice's words: three lines, then 展开 when there is more. A long run summary used to push
 * the conversation off the screen; the whole text is one click away and the card stays small.
 */
function NoticeText({ text }: { text: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [long, setLong] = useState(false);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || open) return;
    const measure = () => setLong(el.scrollHeight > el.clientHeight + 1);
    measure();
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measure);
    observer?.observe(el);
    return () => observer?.disconnect();
  }, [text, open]);
  return (
    <>
      <div ref={ref} className={`ask-text ${open ? "opened" : "clamped"}`}>
        {text}
      </div>
      {(long || open) && (
        <button type="button" className="ask-more" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? "收起" : "展开全文"}
        </button>
      )}
    </>
  );
}

/** An approval: who wants to do what and why, then the exact command. */
export function ApprovalText({ text }: { text: string }) {
  const [what, ...rest] = text.split("\n");
  return (
    <div className="ask-text">
      {what}
      {rest.length > 0 && <pre className="approval-command">{rest.join("\n")}</pre>}
    </div>
  );
}
