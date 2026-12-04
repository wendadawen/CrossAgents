import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Agent } from "@bindings/Agent";
import { entryKey } from "../../lib/transcriptFold";
import { reasonText } from "../../lib/delivery";
import { isPerson } from "../../lib/conversation";
import { queueSourceLabel } from "../../lib/queueSource";
import { MessageTimestamp } from "./MessageTimestamp";
import { SteerItem } from "./SessionSteer";

export function InputDeliveryRow({ item, agents }: { item: Extract<TimelineEntry, { kind: "input_refused" | "unattached_steer" }>; agents: Agent[] }) {
  if (item.kind === "input_refused") {
    const unknown = item.reason === "outcome_unknown";
    const source = isPerson(item.from) ? undefined : item.from?.kind === "notice" ? "系统通知" : item.from?.kind === "orchestrator" ? "编排" : queueSourceLabel(item.from, agents);
    return (
      <div className="turn" data-entry={entryKey(item)} data-refused={item.message_id}>
        <div className="turn-note">{source && `${source} · `}{unknown ? "投递结果未知" : "投递被拒绝"} · {reasonText(item.reason)}</div>
        {item.text && <div className="small">{item.text}</div>}
        <MessageTimestamp at={item.at} kind="reported" />
      </div>
    );
  }
  return <div className="turn" data-entry={entryKey(item)}><SteerItem item={item} agents={agents} /></div>;
}
