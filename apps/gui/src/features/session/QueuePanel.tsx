import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { MessageReceipt } from "@bindings/MessageReceipt";
import { MiniFiles } from "../../ui/Attachments";
import { isPerson } from "../../lib/conversation";
import { queueHeading } from "../../lib/delivery";
import { isKickoff } from "../../lib/messageText";
import { queueSourceLabel } from "../../lib/queueSource";
import { displayName } from "../../lib/text";
import styles from "./QueuePanel.module.css";

const QUEUE_OPEN = "crossagents.queueOpen";

/**
 * "接下来": the full ordered inbox, on the composer's top edge.
 * The inbox owns membership and order. A person’s content stays in its receipt.
 */
export function QueuePanel({ agent, agents, queued, delivery, compact = false }: { agent: Agent; agents: Agent[]; queued: MessageReceipt[]; delivery: DeliveryStatus; compact?: boolean }) {
  const [remembered, setRemembered] = useState(() => {
    try {
      return localStorage.getItem(QUEUE_OPEN) !== "0";
    } catch {
      return true;
    }
  });
  // A phone: one line over the composer, opened by a tap and never
  // remembered open, so it does not stand on the conversation every time it is opened.
  const [opened, setOpened] = useState(false);
  const open = compact ? opened : remembered;
  if (delivery.queued === 0) return null;

  const toggle = () => {
    if (compact) {
      setOpened(!opened);
      return;
    }
    setRemembered(!remembered);
    try {
      localStorage.setItem(QUEUE_OPEN, remembered ? "0" : "1");
    } catch {
      // Remembered for this page only.
    }
  };
  const first = queued[0];
  const firstText = first && !isPerson(first.from) ? (isKickoff(first.input) ? "开始新一轮" : first.input.split("\n")[0]) : "";

  return (
    <div className={`${styles.queue} ${compact ? styles.queueCompact : ""}`.trim()} data-queue-count={delivery.queued}>
      <button className={styles.queueHead} onClick={toggle} aria-expanded={open}>
        <span className="disclosure" aria-hidden="true">
          {open ? "▾" : "▸"}
        </span>
        接下来 · {delivery.queued}
        {compact && !open ? (
          <span className={styles.queuePeek}>{firstText}</span>
        ) : (
          <span className="muted small">{queueHeading(delivery.state, displayName(agent))}</span>
        )}
      </button>
      {open &&
        queued.map((turn) => {
          const person = isPerson(turn.from);
          const label = person ? "你的消息" : turn.from?.kind === "notice" ? "系统通知" : turn.from?.kind === "orchestrator" ? "编排" : queueSourceLabel(turn.from, agents);
          return (
            <div key={turn.message_id} className={styles.queueRow} data-queued-message={turn.message_id}>
              {label && (
                <span className={styles.queueKind} title={`来自${label}`}>
                  {label}
                </span>
              )}
              {!person && !!turn.attachments?.length && <MiniFiles agent={agent.id} files={turn.attachments} />}
              {!person && turn.input && <span className={styles.queueText}>{isKickoff(turn.input) ? "开始新一轮" : turn.input.split("\n")[0]}</span>}
            </div>
          );
        })}
    </div>
  );
}
