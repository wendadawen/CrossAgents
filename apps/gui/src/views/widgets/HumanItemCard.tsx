import { useEffect, useLayoutEffect, useRef, useState, type FormEvent } from "react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import { api, errorText } from "../../api";
import { remaining } from "../../lib/policy";
import { displayName, sessionHref } from "../../lib/text";
import { navigate } from "../../state/router";
import { ErrorBox } from "../../ui";
import { Avatar } from "../../ui/Avatar";

function actionLabel(item: HumanItem): string {
  if (item.kind === "notice") return "告诉你";
  switch (item.action) {
    case "approval":
      return "等你批准";
    case "work":
      return "想在独立分支上动手";
    default:
      return "问你";
  }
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

/** Three-line clamped notice body with expand toggle when overflowing. */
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

/** Shared HumanItem card used by both above-composer QuestionCards (`question`) and in-stream InlineNeeds (`inline`). */
export function HumanItemCard({
  item,
  agent,
  variant,
  own = false,
}: {
  item: HumanItem;
  agent?: Agent;
  variant: "inline" | "question";
  own?: boolean;
}) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [changing, setChanging] = useState(false);
  const [, tick] = useState(0);

  useEffect(() => {
    if (variant !== "question" || !item.timeout_at || item.status !== "open") return;
    const timer = setInterval(() => tick((n) => n + 1), 30_000);
    return () => clearInterval(timer);
  }, [variant, item.timeout_at, item.status]);

  async function runAction(action: () => Promise<unknown>, clearOnDone: boolean) {
    setBusy(true);
    setError(undefined);
    try {
      await action();
      if (clearOnDone) {
        setText("");
        setChanging(false);
      }
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  const answer = (value: string) =>
    runAction(async () => {
      const done = await api.answer(item.id, value);
      if (done.action === "work" && done.run_id) {
        const detail = await api.getRun(done.run_id).catch(() => null);
        if (detail?.run.work_id) navigate("work", detail.run.work_id, detail.run.id);
        else if (detail?.run.planner) navigate("s", detail.run.planner);
      }
    }, true);

  const dismiss = () => runAction(() => api.dismiss(item.id), false);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (text.trim()) void answer(text.trim());
  };

  const prefix = variant === "inline" ? "ia" : "ask";
  const whoClass = `${prefix}-who`;
  const who =
    variant === "question" && own ? null : agent ? (
      <a
        className={whoClass}
        href={sessionHref(agent)}
        title={variant === "inline" ? `打开 ${displayName(agent)} 的会话` : undefined}
      >
        <Avatar agent={agent} size={variant === "inline" ? 16 : 18} />
        {displayName(agent)}
      </a>
    ) : (
      <span className={whoClass}>agent</span>
    );

  if (variant === "question" && item.kind === "notice") {
    return (
      <div className="ask ask-notice">
        <div className="ask-head">
          {who}
          <span className="muted small">告诉你</span>
          <div className="spacer" />
          <button className="ghost small" disabled={busy} onClick={() => void dismiss()}>
            知道了
          </button>
        </div>
        <NoticeText text={item.text} />
        <ErrorBox error={error} />
      </div>
    );
  }

  if (variant === "question" && item.status === "defaulted" && !changing) {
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

  const showTimeout = item.timeout_at && (variant === "inline" || item.status === "open");
  const replyForm = (
    <div className={`${prefix}-reply`}>
      <input
        value={text}
        onChange={(e) => setText(e.target.value)}
        disabled={busy}
        placeholder={item.options.length ? "或者写你自己的回答…" : "你的回答…"}
        aria-label={variant === "inline" ? "你的回答" : undefined}
      />
      <button type="submit" className="primary small" disabled={busy || !text.trim()}>
        回答
      </button>
    </div>
  );

  const body = (
    <>
      <div className={`${prefix}-head`}>
        {who}
        <span className={variant === "inline" ? "ia-what" : "muted small"}>{actionLabel(item)}</span>
        <span className="spacer" />
        {showTimeout && (
          <span
            className={variant === "inline" ? "ia-time" : "muted small"}
            title={new Date(item.timeout_at!).toLocaleString()}
          >
            {remaining(item.timeout_at!)}按默认「{item.default}」
          </span>
        )}
      </div>
      {variant === "inline" ? (
        <div className="ia-text">{item.action === "approval" ? <ApprovalText text={item.text} /> : item.text}</div>
      ) : item.action === "approval" ? (
        <ApprovalText text={item.text} />
      ) : (
        <div className="ask-text">{item.text}</div>
      )}
      {item.detail && (
        <details className={`${prefix}-detail`}>
          <summary className={variant === "inline" ? undefined : "small muted"}>任务说明</summary>
          <div className="pre small">{item.detail}</div>
        </details>
      )}
      {item.kind === "notice" ? (
        <div className="ia-options">
          <button type="button" className="ia-opt" disabled={busy} onClick={() => void dismiss()}>
            知道了
          </button>
        </div>
      ) : (
        <>
          {item.options.length > 0 && (
            <div className={`${prefix}-options`}>
              {item.options.map((option) => (
                <button
                  key={option}
                  type="button"
                  className={`${variant === "inline" ? "ia-opt " : ""}${option === item.default ? "default" : ""}`.trim()}
                  disabled={busy}
                  onClick={() => void answer(option)}
                  title={variant === "inline" && option === item.default ? "没人回答时按这个" : undefined}
                >
                  {option}
                </button>
              ))}
            </div>
          )}
          {!item.action &&
            (variant === "inline" ? (
              <form className="ia-reply" onSubmit={submit}>
                <input
                  value={text}
                  onChange={(e) => setText(e.target.value)}
                  disabled={busy}
                  placeholder={item.options.length ? "或者写你自己的回答…" : "你的回答…"}
                  aria-label="你的回答"
                />
                <button type="submit" className="primary small" disabled={busy || !text.trim()}>
                  回答
                </button>
              </form>
            ) : (
              replyForm
            ))}
        </>
      )}
      <ErrorBox error={error} />
    </>
  );

  if (variant === "question") {
    return (
      <form className="ask" onSubmit={submit}>
        {body}
      </form>
    );
  }
  return (
    <div className="ia" data-question={item.id}>
      {body}
    </div>
  );
}
