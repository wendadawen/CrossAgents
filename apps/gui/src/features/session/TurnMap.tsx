// The marks on the right of a conversation, one per message from a person, like the desktop
// apps of Claude and Codex: the message being read has the longer mark; hovering the marks lists
// the messages, and a click scrolls to one.

import { useEffect, useState, type RefObject } from "react";
import sl from "./StreamLayout.module.css";

import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Transcript } from "@bindings/Transcript";
import { entryKey, receiptOf } from "../../lib/transcriptFold";
import { isPerson } from "../../lib/conversation";

type MapEntry = { id: string; text: string };

export function turnMapEntries(entries: readonly TimelineEntry[], transcript: Transcript): MapEntry[] {
  return entries.flatMap((entry) => {
    if (entry.kind !== "receipt") return [];
    const receipt = receiptOf(transcript, entry.message_id);
    return receipt && isPerson(receipt.from) ? [{ id: entryKey(entry), text: receipt.input }] : [];
  });
}

export function TurnMap({ scroller, entries, onJump }: { scroller: RefObject<HTMLDivElement | null>; entries: MapEntry[]; onJump: (id: string) => void }) {
  const [current, setCurrent] = useState(0);
  const [scrollable, setScrollable] = useState(false);
  const [open, setOpen] = useState(false);

  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const positions = new Map(entries.map(({ id }, index) => [id, index]));
    const update = () => {
      setScrollable(el.scrollHeight > el.clientHeight + 8);
      // The last message whose top has passed near the top of the view; at the end, the last.
      const line = el.getBoundingClientRect().top + Math.min(120, el.clientHeight / 4);
      let at: number | undefined;
      for (const node of el.querySelectorAll<HTMLElement>("[data-receipt][data-entry]")) {
        const index = positions.get(node.dataset.entry ?? "");
        if (index === undefined) continue;
        if (at === undefined || node.getBoundingClientRect().top <= line) at = index;
      }
      if (el.scrollHeight - el.scrollTop - el.clientHeight < 4) at = entries.length - 1;
      setCurrent(at ?? 0);
    };
    update();
    el.addEventListener("scroll", update, { passive: true });
    const ro = new ResizeObserver(update);
    ro.observe(el);
    if (el.firstElementChild) ro.observe(el.firstElementChild);
    return () => {
      el.removeEventListener("scroll", update);
      ro.disconnect();
    };
  }, [scroller, entries]);

  if (entries.length < 2 || !scrollable) return null;

  return (
    <nav className={sl.turnMap} data-turn-map="" aria-label="跳到某条消息" onMouseEnter={() => setOpen(true)} onMouseLeave={() => setOpen(false)}>
      {open && (
        <div className={sl.turnList}>
          <div className={sl.turnListInner}>
            {entries.map((e, i) => (
              <button key={e.id} className={`${sl.turnEntry} ${i === current ? sl.turnEntryOn : ""}`.trim()} onClick={() => onJump(e.id)} title={e.text.slice(0, 300)}>
                <span className={sl.turnText}>{e.text.replace(/\s+/g, " ").trim() || "（空消息）"}</span>
                <span className={`${sl.tick} ${i === current ? sl.tickOn : ""}`.trim()} />
              </button>
            ))}
          </div>
        </div>
      )}
      <div className={sl.turnTicks}>
        {entries.map((e, i) => (
          <button key={e.id} className={`${sl.tick} ${i === current ? sl.tickOn : ""}`.trim()} onClick={() => onJump(e.id)} aria-label={`第 ${i + 1} 条消息`} />
        ))}
      </div>
    </nav>
  );
}
