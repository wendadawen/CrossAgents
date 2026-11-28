import { useState, type FormEvent } from "react";
import { ArrowRight, CheckCircle2 } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import { api, errorText } from "../api";
import { useRunTree } from "../App";
import { Avatar, ErrorBox, ago, displayName, useAgents } from "../components";
import { remaining } from "../lib/policy";
import { todoItems, type TodoItem } from "../lib/todos";
import { useQuestions } from "../questions";
import { navigate } from "../router";

const ACTION_KIND: Record<TodoItem["kind"], string> = {
  approval: "等你批准",
  question: "等你回答",
  notice: "通知",
  acceptance: "待验收",
  failure: "需处理",
};

function OpenQuestionCard({
  item,
  agent,
}: {
  item: HumanItem;
  agent?: Agent;
}) {
  const [reply, setReply] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  async function run(fn: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await fn();
      setReply("");
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  const submitCustom = (e: FormEvent) => {
    e.preventDefault();
    const val = reply.trim();
    if (!val) return;
    void run(() => api.answer(item.id, val));
  };

  const kindLabel =
    item.kind === "notice"
      ? "通知"
      : item.action === "approval"
        ? "等你批准"
        : item.action === "work"
          ? "分支提案"
          : "问你";

  const toneClass = item.kind === "notice" ? "" : "warn";

  function openTarget() {
    if (item.action === "approval" && item.run_id) {
      if (item.task_id) navigate("runs", item.run_id, "tasks", item.task_id);
      else navigate("runs", item.run_id);
      return;
    }
    navigate("s", item.from, "questions", item.id);
  }

  return (
    <article className="ca-todo-card">
      <div className="ca-todo-top">
        <div className="ca-todo-agent">
          {agent && <Avatar agent={agent} size={22} />}
          <span className="truncate">{agent ? displayName(agent) : item.from}</span>
          <span className={`chip small ${toneClass}`}>{kindLabel}</span>
        </div>
        <span className="muted small">{ago(item.created_at)}</span>
      </div>

      <p className="ca-todo-summary">{item.text}</p>
      {item.detail && <p className="ca-todo-detail">{item.detail}</p>}
      {item.timeout_at && item.default && (
        <div className="muted small">
          {remaining(item.timeout_at)}按默认「{item.default}」
        </div>
      )}

      {item.kind === "notice" ? (
        <div className="ca-todo-actions">
          <button
            type="button"
            className="primary small"
            disabled={busy}
            onClick={() => void run(() => api.dismiss(item.id))}
          >
            知道了
          </button>
          <button type="button" className="ghost small" onClick={openTarget}>
            查看对话
            <ArrowRight size={13} />
          </button>
        </div>
      ) : (
        <>
          {item.options.length > 0 && (
            <div className="ca-todo-actions">
              {item.options.map((opt, idx) => (
                <button
                  key={opt}
                  type="button"
                  disabled={busy}
                  className={idx === 0 || opt === item.default ? "primary small" : "ghost small"}
                  onClick={() => void run(() => api.answer(item.id, opt))}
                >
                  {opt}
                </button>
              ))}
              <button type="button" className="ghost small" onClick={openTarget}>
                查看对话
                <ArrowRight size={13} />
              </button>
            </div>
          )}
          {!item.action && (
            <form className="ca-todo-reply" onSubmit={submitCustom}>
              <input
                value={reply}
                onChange={(e) => setReply(e.target.value)}
                placeholder={item.options.length ? "或者写你自己的回答…" : "输入回答…"}
                aria-label="回复内容"
              />
              <button type="submit" className="primary small" disabled={busy || !reply.trim()}>
                回答
              </button>
              {!item.options.length && (
                <button type="button" className="ghost small" onClick={openTarget}>
                  查看对话
                </button>
              )}
            </form>
          )}
          {item.action && item.options.length === 0 && (
            <div className="ca-todo-actions">
              <button type="button" className="primary small" onClick={openTarget}>
                去处理
                <ArrowRight size={13} />
              </button>
            </div>
          )}
        </>
      )}

      <ErrorBox error={error} />
    </article>
  );
}

export function TodosView() {
  const questions = useQuestions();
  const runs = useRunTree();
  const agents = useAgents();

  const allAgents = agents.data ?? [];
  const openQuestions = (questions.data?.items ?? []).filter((q) => q.status === "open");
  const openIds = new Set(openQuestions.map((q) => q.id));

  const derivedTodos = todoItems({
    items: questions.data?.items ?? [],
    runs: runs.data ?? [],
    now: Date.now(),
  }).filter((item) => !openIds.has(item.id));

  const totalCount = openQuestions.length + derivedTodos.length;

  return (
    <div className="ca-detail-main">
      <div className="ca-root-head">
        <h2>待办</h2>
        <span className="chip small">{totalCount} 项</span>
      </div>
      <div className="ca-root-scroll">
        <div className="ca-root-inner">
          <ErrorBox error={questions.error || runs.error} />
          {totalCount === 0 ? (
            <div className="ca-todo-card" style={{ alignItems: "center", padding: "40px 20px", textAlign: "center" }}>
              <CheckCircle2 size={28} style={{ color: "var(--ok)" }} />
              <div style={{ fontWeight: 600 }}>暂时没有待处理事项</div>
              <div className="muted small">需要你确认权限、审批方案或验收成果时，都会汇总到这里。</div>
            </div>
          ) : (
            <>
              {openQuestions.map((q) => (
                <OpenQuestionCard
                  key={q.id}
                  item={q}
                  agent={allAgents.find((a) => a.id === q.from)}
                />
              ))}
              {derivedTodos.map((item) => {
                const agent = allAgents.find((a) => a.id === item.agent);
                return (
                  <article key={item.id} className="ca-todo-card">
                    <div className="ca-todo-top">
                      <div className="ca-todo-agent">
                        {agent && <Avatar agent={agent} size={22} />}
                        <span className="truncate">{agent ? displayName(agent) : item.agent}</span>
                        <span className={`chip small ${item.kind === "failure" ? "danger" : "warn"}`}>
                          {ACTION_KIND[item.kind]}
                        </span>
                      </div>
                      <span className="muted small">{ago(item.since)}</span>
                    </div>
                    <p className="ca-todo-summary">{item.summary}</p>
                    {item.reason && <div className="setting-hint">{item.reason}</div>}
                    {item.href && (
                      <div className="ca-todo-actions">
                        <a className="button primary small" href={item.href}>
                          去处理
                          <ArrowRight size={13} />
                        </a>
                      </div>
                    )}
                  </article>
                );
              })}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
