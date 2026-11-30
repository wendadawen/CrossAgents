// System notices, as a person sees them (lib/noticeStrip.ts): one line over the input while they
// wait for the agent, a small folded card in the conversation once it has read them. Every row is
// one line, so a phone shows the same thing without piling up.

import { useState } from "react";
import { ChevronRight } from "lucide-react";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { CopyButton } from "../components";
import { cardTitle, needsHandling, parseNotices, stripLine, type NoticeItem } from "../lib/noticeStrip";

/** The fold mark: a chevron that turns down when open. */
function Fold({ open }: { open: boolean }) {
  return <ChevronRight size={13} className={`notice-fold ${open ? "open" : ""}`.trim()} aria-hidden="true" />;
}

/** One notice: its Chinese line; a click shows the hub's original under it. */
function NoticeRow({ item }: { item: NoticeItem }) {
  const [open, setOpen] = useState(false);
  return (
    <li className={`notice-item ${needsHandling(item) ? "notice-item-hot" : ""}`.trim()}>
      <button className="notice-item-line" onClick={() => setOpen(!open)} aria-expanded={open} title={open ? "收起原文" : "看原文"}>
        <span className="notice-dot" aria-hidden="true" />
        <span className="notice-item-text">{item.summary}</span>
        <Fold open={open} />
      </button>
      {open && <div className="notice-raw">{item.line}</div>}
    </li>
  );
}

function NoticeList({ items }: { items: NoticeItem[] }) {
  return (
    <ul className="notice-list">
      {items.map((item, i) => (
        <NoticeRow key={i} item={item} />
      ))}
    </ul>
  );
}

/**
 * 「系统通知 3 条 · 1 条要处理」 over the input: the notices the agent has not read yet. Quiet
 * unless one asks for a decision; gone once they are delivered (the turn starts).
 */
export function NoticeStrip({ waiting }: { waiting: TranscriptTurn[] }) {
  const [open, setOpen] = useState(false);
  const items = waiting.flatMap((turn) => parseNotices(turn.input));
  if (!items.length) return null;
  const { text, hot } = stripLine(items);
  return (
    <div className={`notice-strip ${hot ? "notice-strip-hot" : ""}`.trim()}>
      <button className="notice-strip-head" onClick={() => setOpen(!open)} aria-expanded={open}>
        <span className={`notice-dot ${hot ? "notice-dot-hot" : ""}`.trim()} aria-hidden="true" />
        <span className="notice-strip-text">{text}</span>
        {!open && <span className="notice-strip-hint">送达后自动消失</span>}
        <Fold open={open} />
      </button>
      {open && <NoticeList items={items} />}
    </div>
  );
}

/** A delivered notice message in the conversation: 「系统通知 · N 条」, opened on a click. */
export function NoticeCard({ turn }: { turn: TranscriptTurn }) {
  const [open, setOpen] = useState(false);
  const items = parseNotices(turn.input);
  if (!items.length) return null;
  const hot = items.some(needsHandling);
  return (
    <div className={`notice-card ${open ? "open" : ""}`.trim()}>
      <button className="notice-card-line" onClick={() => setOpen(!open)} aria-expanded={open}>
        <span className={`notice-dot ${hot ? "notice-dot-hot" : ""}`.trim()} aria-hidden="true" />
        <span className="notice-card-title">{cardTitle(items)}</span>
        {!open && <span className="notice-card-peek">{items[0].summary}</span>}
        <Fold open={open} />
      </button>
      {open && (
        <div className="notice-card-body">
          <NoticeList items={items} />
          <div className="copy-row">
            <CopyButton className="msg-copy" text={turn.input} iconOnly title="复制通知原文" />
          </div>
        </div>
      )}
    </div>
  );
}
