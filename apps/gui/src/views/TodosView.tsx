// 待办 (docs/design/v3/v3-d-todo.png, v3-p-todo.png): one line per thing that waits for the
// person, status word on the left, what and who in the middle, the actions on the right. The
// list is lib/todos.ts's todoItems, the same one the rail and the tabbar count, so the badge and
// this page always agree. Nothing waiting: the page shows its title and nothing else.

import { useState, type FormEvent } from "react";
import type { HumanItem } from "@bindings/HumanItem";
import { api, errorText } from "../api";
import { useRunTree } from "../App";
import { ErrorBox, ago, displayName, useAgents } from "../components";
import { remaining } from "../lib/policy";
import { useIsNarrow } from "../lib/layout";
import { dismissTodo, todoItems, type TodoItem } from "../lib/todos";
import { useQuestions } from "../questions";
import { navigate } from "../router";
import "../usage.css";

/** The one status word a line starts with. */
function stateWord(item: TodoItem, human?: HumanItem): { word: string; tone: "you" | "back" | "" } {
  if (item.kind === "failure") return { word: "出错", tone: "back" };
  if (item.kind === "notice") return { word: "通知", tone: "" };
  if (item.kind === "acceptance") return { word: "待验收", tone: "you" };
  if (item.kind === "approval") return { word: "待批准", tone: "you" };
  if (human?.action === "work") return { word: "待确认", tone: "you" };
  return { word: "待回答", tone: "you" };
}

function TodoRow({ item, human, who, onDismiss }: { item: TodoItem; human?: HumanItem; who: string; onDismiss: () => void }) {
  const [reply, setReply] = useState("");
  const [replying, setReplying] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const narrow = useIsNarrow();

  async function run(fn: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await fn();
      setReply("");
      setReplying(false);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const val = reply.trim();
    if (!val || !human) return;
    void run(() => api.answer(human.id, val));
  };

  const open = () => {
    if (item.href) location.hash = item.href.slice(1);
    else if (human) navigate("s", human.from, "questions", human.id);
  };

  const state = stateWord(item, human);
  const meta = [who, human?.timeout_at && human.default ? `${remaining(human.timeout_at)}按默认「${human.default}」` : undefined, ago(item.since)]
    .filter(Boolean)
    .join("，");
  const tip = human?.detail ? human.detail : item.reason;
  const options = human && human.kind !== "notice" ? human.options : [];
  const freeAnswer = Boolean(human && human.kind !== "notice" && !human.action);
  // One filled button per line at most: the default answer, else the only way forward.
  const primaryOpt = human?.default && options.includes(human.default) ? human.default : options.length <= 2 ? options[0] : undefined;
  const answerPrimary = freeAnswer && !options.length;
  const openPrimary = !primaryOpt && !answerPrimary && human?.kind !== "notice";
  // A failure has no HumanItem to dismiss on the hub: 「知道了」 is this device's own memory (lib/todos).
  const dismissable = item.kind === "failure";
  const dismiss = () => {
    dismissTodo(item);
    onDismiss();
  };

  return (
    <li className="ca-pg-item">
      <span className={`v3-st ${state.tone}`.trim()}>{state.word}</span>
      <div className="ca-pg-item-what">
        <b className={tip ? "v3-tip" : undefined} title={tip}>
          {item.summary}
        </b>
        <span>{meta}</span>
      </div>
      {narrow ? (
        // A phone (docs/design/v4 §6.5): the answers in one row that scrolls rather than wraps,
        // the default one filled; under it, two plain links. At most one filled button a card.
        <>
          {(options.length > 0 || human?.kind === "notice" || dismissable) && (
            <div className="ca-pg-item-opts">
              {human?.kind === "notice" && (
                <button type="button" className="v3-btn" disabled={busy} onClick={() => void run(() => api.dismiss(human.id))}>
                  知道了
                </button>
              )}
              {dismissable && (
                <button type="button" className="v3-btn" onClick={dismiss}>
                  知道了
                </button>
              )}
              {options.map((opt) => (
                <button
                  key={opt}
                  type="button"
                  disabled={busy}
                  className={`v3-btn${opt === human?.default ? " primary" : ""}`}
                  onClick={() => void run(() => api.answer(human!.id, opt))}
                >
                  {opt}
                </button>
              ))}
            </div>
          )}
          {((freeAnswer && !replying) || item.href || human) && (
            <div className="ca-pg-item-links">
              {freeAnswer && !replying && (
                <button type="button" className={answerPrimary ? "v3-btn primary" : "ca-pg-link"} onClick={() => setReplying(true)}>
                  {answerPrimary ? "回答" : "写回答"}
                </button>
              )}
              {(item.href || human) && (
                <button type="button" className="ca-pg-link" onClick={open}>
                  {human && !human.action ? "打开对话" : "查看"}
                </button>
              )}
            </div>
          )}
        </>
      ) : (
      <div className="ca-pg-item-acts">
        {human?.kind === "notice" && (
          <button type="button" className="v3-btn" disabled={busy} onClick={() => void run(() => api.dismiss(human.id))}>
            知道了
          </button>
        )}
        {dismissable && (
          <button type="button" className="v3-btn" onClick={dismiss}>
            知道了
          </button>
        )}
        {options.map((opt) => (
          <button
            key={opt}
            type="button"
            disabled={busy}
            className={`v3-btn${opt === primaryOpt ? " primary" : ""}`}
            onClick={() => void run(() => api.answer(human!.id, opt))}
          >
            {opt}
          </button>
        ))}
        {freeAnswer && !replying && (
          <button type="button" className={`v3-btn${answerPrimary ? " primary" : ""}`} onClick={() => setReplying(true)}>
            回答
          </button>
        )}
        {(item.href || human) && (
          <button
            type="button"
            className={`v3-btn${openPrimary ? " primary" : ""}`}
            onClick={open}
          >
            {human && !human.action ? "打开对话" : "查看"}
          </button>
        )}
      </div>
      )}
      {replying && (
        <form className="ca-pg-reply" onSubmit={submit}>
          <input value={reply} onChange={(e) => setReply(e.target.value)} placeholder="回答" aria-label="回答内容" autoFocus />
          <button type="submit" className="v3-btn primary" disabled={busy || !reply.trim()}>
            发送
          </button>
          <button type="button" className="v3-btn" onClick={() => setReplying(false)}>
            取消
          </button>
        </form>
      )}
      {error && (
        <div className="ca-pg-item-error">
          <ErrorBox error={error} />
        </div>
      )}
    </li>
  );
}

export function TodosView() {
  const questions = useQuestions();
  const runs = useRunTree();
  const agents = useAgents();
  const allAgents = agents.data ?? [];
  // 「知道了」 changes only the device's dismissals, not the data: re-derive the list on it.
  const [, setDismissals] = useState(0);
  const onDismiss = () => setDismissals((n) => n + 1);
  const humans = new Map((questions.data?.items ?? []).map((q) => [q.id, q]));
  // The same call, with the same inputs, as the rail's and the tabbar's count (App.tsx).
  const items = todoItems({ items: questions.data?.items ?? [], runs: runs.data ?? [], now: Date.now() });

  return (
    <div className="ca-pg">
      <div className="ca-pg-in">
        <h1 className="ca-pg-title">待办</h1>
        <ErrorBox error={questions.error || runs.error} />
        {items.length > 0 && (
          <ul className="ca-pg-items">
            {items.map((item) => {
              const human = humans.get(item.id);
              const agent = allAgents.find((a) => a.id === item.agent);
              return <TodoRow key={item.id} item={item} human={human} who={agent ? displayName(agent) : item.agent} onDismiss={onDismiss} />;
            })}
          </ul>
        )}
      </div>
    </div>
  );
}
