// 需要你, in the event stream: a question or
// an approval the person has to answer sits where it happened, with its options as buttons —
// the same item the strip above the composer shows, answered from either place.

import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import { HumanItemCard } from "../../ui/HumanItemCard";
import "./InlineAsk.module.css";

export function InlineNeeds({
  items,
  agents,
  onAnswer,
  onDismiss,
}: {
  items: HumanItem[];
  agents: Agent[];
  onAnswer: (itemId: string, value: string) => Promise<void>;
  onDismiss: (itemId: string) => Promise<void>;
}) {
  if (!items.length) return null;
  return (
    <div className="inline-needs" role="region" aria-label="需要你">
      <div className="in-head" title="和输入框上方的「需要你」是同一条待办：在这里答了，那边也就答了">
        需要你 · {items.length}
      </div>
      {items.map((item) => (
        <HumanItemCard
          key={item.id}
          item={item}
          agent={agents.find((a) => a.id === item.from)}
          variant="inline"
          onAnswer={onAnswer}
          onDismiss={onDismiss}
        />
      ))}
    </div>
  );
}
