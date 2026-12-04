import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Transcript } from "@bindings/Transcript";
import { OneLine } from "../../ui";
import { MessageTimestamp } from "./MessageTimestamp";
import { approvalPresentation, linkedApprovalTurn } from "./approvalModel";

export function ApprovalRow({ entry, transcript, onJump }: {
  entry: Extract<TimelineEntry, { kind: "approval" }>;
  transcript: Transcript;
  onJump: (id: string) => void;
}) {
  const presentation = approvalPresentation(entry.receipt);
  const linked = linkedApprovalTurn(entry.receipt, entry.link, transcript);
  return (
    <div className="turn" data-entry={String(entry.seq)} data-approval="" data-resolution={entry.receipt.resolution?.kind ?? "pending"} data-delivery={entry.receipt.delivery?.evidence.kind ?? "absent"}>
      <OneLine tone={presentation.tone} title="权限审批" summary={entry.title || undefined} icon={<span aria-hidden="true">◇</span>}>
        {entry.title && <div className="pre small">{entry.title}</div>}
        {presentation.deliveryReason && <div className="small muted">{presentation.deliveryReason}</div>}
        {linked && <button type="button" className="ghost small" onClick={() => onJump(String(linked.seq))}>查看关联工具 ↗</button>}
        <MessageTimestamp at={entry.at} kind="reported" />
      </OneLine>
      <div className="turn-note small" role="status">{presentation.label} · {presentation.delivery}</div>
    </div>
  );
}
