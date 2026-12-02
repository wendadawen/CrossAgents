// One thing that waits for the person, with the buttons that deal with it. The same card is
// the top of the conversation list (it says which conversation it is from) and, later, sits above a conversation's input (it says who is asking). Once handled it
// turns into one line with the result word; whoever holds the list takes it away after a moment.
import { useState, type FormEvent, type ReactNode } from "react";
import { Check } from "lucide-react";
import { Avatar } from "../../ui/Avatar";
import { Button, type ButtonVariant } from "../../ui/Button";
import { useAutoFocus } from "../../platform/input";
import type { WaitItem } from "./model";
import styles from "./WaitCard.module.css";

export type WaitCardProps = {
  item: WaitItem;
  /** `conversation`: the line above says which conversation (a click goes there); `who`: who is asking. */
  from?: "conversation" | "who";
  /** Set once handled: the card shows this one line instead of its buttons. */
  result?: string | null;
  busy?: boolean;
  error?: string | null;
  /** An option or the person's own words. */
  onAnswer: (answer: string) => void;
  onMerge: () => void;
  /** Go to a route (the conversation, the plan). */
  onOpen: (route: string) => void;
};

/** `pnpm add qrcode` in 「Lin 要运行 pnpm add qrcode」 is a command: set it in code type. */
function WhatText({ item }: { item: WaitItem }) {
  const run = /^(.+? 要运行 )(.+)$/s.exec(item.text);
  if (item.kind !== "confirm" || !run) return <>{item.text}</>;
  return (
    <>
      {run[1]}
      <code className={styles.code}>{run[2]}</code>
    </>
  );
}

/** An option that declines is a quiet button; the default one, or else the first other one, is the filled one. */
const declines = (option: string) => /^(拒绝|不允许|不用|不要|否)$/.test(option.trim());
const optionLabel = (option: string) => (option.trim() === "拒绝" ? "不允许" : option);

function Options({ item, busy, onAnswer, extra }: { item: WaitItem; busy?: boolean; onAnswer: (a: string) => void; extra?: ReactNode }) {
  const primary = item.kind === "question" ? undefined : (item.defaultOption && item.options.includes(item.defaultOption) ? item.defaultOption : item.options.find((o) => !declines(o)));
  return (
    <div className={styles.acts}>
      {item.options.map((option) => {
        const variant: ButtonVariant = option === primary ? "primary" : declines(option) ? "ghost" : "secondary";
        return (
          <Button key={option} size="sm" variant={variant} disabled={busy} onClick={() => onAnswer(option)}>
            {optionLabel(option)}
          </Button>
        );
      })}
      {extra}
    </div>
  );
}

export function WaitCard({ item, from = "conversation", result, busy, error, onAnswer, onMerge, onOpen }: WaitCardProps) {
  const mergeLabel = item.doneWord.replace(/^已/, "");
  const [writing, setWriting] = useState(false);
  const [draft, setDraft] = useState("");
  const canAutoFocus = useAutoFocus();
  const done = result != null;
  const fromLine = (
    <>
      <Avatar name={item.who.name} size={20} />
      <span className={styles.fromText}>{from === "conversation" ? item.conversation.title : item.who.name}</span>
    </>
  );
  const send = (e: FormEvent) => {
    e.preventDefault();
    const text = draft.trim();
    if (text) onAnswer(text);
  };

  const actions =
    item.kind === "plan" ? (
      <div className={styles.acts}>
        <Button size="sm" variant="primary" onClick={() => onOpen(item.route)}>
          看计划
        </Button>
      </div>
    ) : item.kind === "merge" ? (
      <div className={styles.acts}>
        <span className={styles.shrink}>
          <Button size="sm" variant="primary" disabled={busy} onClick={onMerge}>
            <span className={styles.label} title={mergeLabel}>
              {mergeLabel}
            </span>
          </Button>
        </span>
        <Button size="sm" variant="ghost" onClick={() => onOpen(item.route)}>
          看看
        </Button>
      </div>
    ) : (
      <Options
        item={item}
        busy={busy}
        onAnswer={onAnswer}
        extra={
          item.canWrite ? (
            <Button size="sm" variant={item.options.length ? "ghost" : "primary"} disabled={busy} onClick={() => setWriting(true)}>
              {item.options.length ? "自己写" : "回答"}
            </Button>
          ) : null
        }
      />
    );

  return (
    <article className={`${styles.card} ${done ? styles.done : ""}`} data-wait={item.id} data-kind={item.kind}>
      <div className={styles.top}>
        {from === "conversation" ? (
          <button type="button" className={styles.from} onClick={() => onOpen(item.conversation.route)} aria-label={`打开对话：${item.conversation.title}`}>
            {fromLine}
          </button>
        ) : (
          <div className={styles.from}>{fromLine}</div>
        )}
        {done && (
          <div className={styles.result} role="status">
            <Check size={13} aria-hidden="true" />
            <span>{result}</span>
          </div>
        )}
      </div>
      {done ? (
        <p className={styles.what}>
          <WhatText item={item} />
        </p>
      ) : writing ? (
        <>
          <p className={styles.what}>
            <WhatText item={item} />
          </p>
          <form className={styles.reply} onSubmit={send}>
            <input className={styles.input} value={draft} onChange={(e) => setDraft(e.target.value)} placeholder="回答" aria-label="回答内容" autoFocus={canAutoFocus} />
            <Button type="submit" size="sm" variant="primary" disabled={busy || !draft.trim()}>
              发送
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setWriting(false)}>
              取消
            </Button>
          </form>
        </>
      ) : (
        <div className={styles.row2}>
          <p className={styles.what}>
            <WhatText item={item} />
          </p>
          {actions}
        </div>
      )}
      {error ? <p className={styles.error}>{error}</p> : null}
    </article>
  );
}
