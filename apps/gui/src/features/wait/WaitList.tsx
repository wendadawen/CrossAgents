// 「等你 N」: the block at the top of the conversation list (docs/design/v5 README §3.3). It shows
// nothing when nothing waits. A handled card stays one line with its result until the page drops it.
import { useState } from "react";
import { Dot } from "../../ui/Dot";
import { WaitCard } from "./WaitCard";
import { visibleWaits, type WaitItem } from "./model";
import styles from "./WaitList.module.css";

export type WaitEntry = {
  item: WaitItem;
  /** Set once handled. */
  result?: string;
  busy?: boolean;
  error?: string | null;
};

export type WaitListProps = {
  entries: readonly WaitEntry[];
  /** Cards shown before 「还有 N 项」. */
  cap?: number;
  onAnswer: (item: WaitItem, answer: string) => void;
  onMerge: (item: WaitItem) => void;
  onOpen: (route: string) => void;
};

export function WaitList({ entries, cap = 3, onAnswer, onMerge, onOpen }: WaitListProps) {
  const [expanded, setExpanded] = useState(false);
  if (!entries.length) return null;
  const waiting = entries.filter((e) => e.result == null).length;
  const { items: shown, remaining } = visibleWaits(entries, { cap, expanded });
  return (
    <section className={styles.waits} aria-label="等你">
      <div className={styles.head}>
        <Dot status="wait" label="等你" />
        <span>等你 {waiting}</span>
      </div>
      {shown.map((e) => (
        <WaitCard
          key={e.item.id}
          item={e.item}
          result={e.result}
          busy={e.busy}
          error={e.error}
          onAnswer={(answer) => onAnswer(e.item, answer)}
          onMerge={() => onMerge(e.item)}
          onOpen={onOpen}
        />
      ))}
      {remaining > 0 && (
        <button type="button" className={styles.more} onClick={() => setExpanded(true)}>
          还有 {remaining} 项
        </button>
      )}
    </section>
  );
}
