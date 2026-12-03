import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { MiniFiles } from "../../ui/Attachments";
import { inQueue } from "../../lib/conversation";
import { queueHeading } from "../../lib/delivery";
import { isKickoff } from "../../lib/messageText";
import { queueSourceLabel } from "../../lib/queueSource";
import { displayName } from "../../lib/text";
import styles from "./QueuePanel.module.css";

const QUEUE_OPEN = "crossagents.queueOpen";

/**
 * "接下来": messages from the orchestrator waiting for their turn, on the composer's top edge.
 * A person's own message never moves here — its row stays in the conversation, which says
 * 排队中 · 原因 on the bubble itself. These are shown
 * as they are; the hub owns when they go out.
 */
export function QueuePanel({ agent, agents, queued: waiting, delivery, compact = false }: { agent: Agent; agents: Agent[]; queued: TranscriptTurn[]; delivery: DeliveryStatus; compact?: boolean }) {
  // System notices never wait in 排队 and are not shown at all.
  const queued = waiting.filter(inQueue);
  return <Queue agent={agent} agents={agents} queued={queued} delivery={delivery} compact={compact} />;
}

function Queue({ agent, agents, queued, delivery, compact }: { agent: Agent; agents: Agent[]; queued: TranscriptTurn[]; delivery: DeliveryStatus; compact: boolean }) {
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
  if (!queued.length) return null;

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
  const firstText = queued[0]?.input ? (isKickoff(queued[0].input) ? "开始新一轮" : queued[0].input.split("\n")[0]) : "";

  return (
    <div className={`${styles.queue} ${compact ? styles.queueCompact : ""}`.trim()}>
      <button className={styles.queueHead} onClick={toggle} aria-expanded={open}>
        <span className="disclosure" aria-hidden="true">
          {open ? "▾" : "▸"}
        </span>
        接下来 · {queued.length}
        {compact && !open ? (
          <span className={styles.queuePeek}>{firstText}</span>
        ) : (
          <span className="muted small">{queueHeading(delivery.state, displayName(agent))}</span>
        )}
      </button>
      {open &&
        queued.map((turn) => {
          const label = queueSourceLabel(turn.from, agents);
          return (
            <div key={turn.message_id} className={styles.queueRow}>
              {label && (
                <span className={styles.queueKind} title={`来自${label}`}>
                  {label}
                </span>
              )}
              {!!turn.attachments?.length && <MiniFiles agent={agent.id} files={turn.attachments} />}
              {turn.input && <span className={styles.queueText}>{isKickoff(turn.input) ? "开始新一轮" : turn.input.split("\n")[0]}</span>}
            </div>
          );
        })}
    </div>
  );
}
