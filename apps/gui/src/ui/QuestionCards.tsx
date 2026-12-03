// What agents put in front of the person: questions to answer right
// here, notices to read, and answers that were defaults because nobody answered in time.

import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import { questionsFrom } from "../lib/conversation";
import { pending } from "../lib/questionRoute";
import { HumanItemCard } from "./HumanItemCard";

/** Cards shown before the rest go behind "还有 N 个". */
const FIT = 3;

/**
 * What waits for the person. `from` narrows it to one agent's own items: a conversation shows
 * only what its agent asked, never another session's questions (lib/conversation.ts).
 */
export function QuestionCards({
  items: allItems,
  agents,
  from,
  onAnswer,
  onDismiss,
}: {
  items: HumanItem[];
  agents: Agent[];
  from?: string;
  onAnswer: (itemId: string, value: string) => Promise<void>;
  onDismiss: (itemId: string) => Promise<void>;
}) {
  const [all, setAll] = useState(false);
  const items = questionsFrom(pending(allItems), from);
  if (!items.length) return null;
  const shown = all ? items : items.slice(0, FIT);
  return (
    <div className="asks" role="region" aria-label="等你回答">
      {shown.map((item) => (
        <HumanItemCard
          key={item.id}
          item={item}
          agent={agents.find((a) => a.id === item.from)}
          variant="question"
          own={from !== undefined}
          onAnswer={onAnswer}
          onDismiss={onDismiss}
        />
      ))}
      {items.length > shown.length && (
        <button className="tools-more" onClick={() => setAll(true)}>
          还有 {items.length - shown.length} 个
        </button>
      )}
    </div>
  );
}
