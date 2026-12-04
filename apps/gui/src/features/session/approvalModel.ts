import type { ApprovalReceipt } from "@bindings/ApprovalReceipt";
import type { ApprovalResolution } from "@bindings/ApprovalResolution";
import type { ProtocolToolCallLink } from "@bindings/ProtocolToolCallLink";
import type { Transcript } from "@bindings/Transcript";
import { sameApprovalKey, turnsOf } from "../../lib/transcriptFold.ts";
import { sameToolKey } from "../../lib/toolcallObservation.ts";

/** Independently display the owner's decision and the actual transport evidence. */
function approvalDecision(resolution: ApprovalResolution | null) {
  if (!resolution) return { label: "等待审批", tone: "running" } as const;
  switch (resolution.kind) {
    case "allowed":
      return { label: `${resolution.reason === "human" ? "人工" : "策略"}允许（${resolution.scope === "once" ? "本次" : "本会话"}）`, tone: "ok" } as const;
    case "denied": {
      const labels = {
        human: "人工拒绝", policy: "策略拒绝", expired: "审批已到期",
        dismissed: "关闭审批，已拒绝", recovery_unavailable: "恢复时拒绝", store_failed: "存储失败，已拒绝", disconnected: "连接断开，已拒绝",
      };
      return { label: labels[resolution.reason], tone: "danger" } as const;
    }
    case "cancelled": {
      const labels = { human: "人工取消", vendor: "协议取消", session_ended: "会话结束，审批取消", disconnected: "连接断开，审批取消" };
      return { label: labels[resolution.reason], tone: "warn" } as const;
    }
    case "unknown":
      return { label: resolution.reason === "legacy_missing_evidence" ? "审批结果未知（历史记录）" : "审批结果未知", tone: "warn" } as const;
  }
}

export function approvalPresentation(receipt?: ApprovalReceipt): { label: string; tone: "ok" | "danger" | "warn" | "running"; delivery: string; deliveryReason?: string } {
  const decision = receipt ? approvalDecision(receipt.resolution) : { label: "审批结果未知（历史记录）", tone: "warn" } as const;
  const delivery = receipt?.delivery;
  if (!delivery) return { ...decision, delivery: "尚无送达证据" };
  const actions = { allow: "允许", allow_for_session: "本会话允许", deny: "拒绝", cancel: "取消" };
  const evidence = { queued: "待送达", unknown: "送达情况未知", write_failed: "送达失败", written: "已写入传输", acknowledged: "已确认送达" };
  const label = `${evidence[delivery.evidence.kind]}（${actions[delivery.action]}）`;
  if (delivery.evidence.kind === "write_failed") {
    const reasons = { queue_closed: "发送队列已关闭", disconnected_before_write: "写入前连接断开", transport_rejected: "传输端拒绝" };
    return { ...decision, delivery: label, deliveryReason: reasons[delivery.evidence.reason] };
  }
  if (delivery.evidence.kind === "unknown") {
    const reasons = { disconnected: "连接断开", write_unconfirmed: "写入未经确认", transport_lost: "传输状态丢失", recovery: "恢复时无送达证据" };
    return { ...decision, delivery: label, deliveryReason: reasons[delivery.evidence.reason] };
  }
  return { ...decision, delivery: label };
}

/** A link remains exact even if another turn or session reused the vendor call id. */
export function linkedApprovalTurn(receipt: ApprovalReceipt, link: ProtocolToolCallLink | null, transcript: Transcript) {
  if (!link || link.related.kind !== "approval" || !sameApprovalKey(link.related.key, receipt.key)) return undefined;
  return turnsOf(transcript).find(turn => turn.message_id === link.call.message_id &&
    turn.items.some(item => item.type === "tool_call" && sameToolKey(item.key, link.call)));
}
