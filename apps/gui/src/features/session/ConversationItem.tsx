import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { RunDetail } from "@bindings/RunDetail";
import { activityWord, taskWord } from "../../lib/taskWord";
import type { Transcript } from "@bindings/Transcript";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import { HandoffLine } from "../../ui/Handoff";
import type { SegmentMark } from "../../lib/segments";
import type { WorkDecision } from "../../lib/workNotes";
import {
  RoundDivider,
  SegmentDivider,
  SwitchNote,
  WorkNote,
  type RoundMark,
} from "./ConversationNotes";
import { ApprovalRow, ReceiptRow, TurnRow } from "./TurnRow";
import { entryKey, receiptOf } from "../../lib/transcriptFold";
import { reasonText } from "../../lib/delivery";
import { isPerson } from "../../lib/conversation";
import { queueSourceLabel } from "../../lib/queueSource";
import { MessageTimestamp } from "./MessageTimestamp";
import { SteerItem } from "./SessionSteer";
import { TimelineNoticeRow } from "./TimelineNotice";
import type { NoticeEntry } from "./TimelineNoticeModel";
import type { Note } from "./types";

type WorkDecisionWithAt = WorkDecision;
type RoundNote = RoundMark & { round_id: string };
type SegmentNote = SegmentMark & { segment_id: string };
export type ConversationStreamEntry = TimelineEntry | Handoff | WorkDecisionWithAt | RoundNote | SegmentNote;

/** Merges fallback client-side run/segment/handoff annotations not already materialized by backend timeline entries. */
export function mergeStreamNotes(
  entries: readonly TimelineEntry[],
  handoffs: readonly Handoff[],
  works: readonly WorkDecision[],
  rounds?: readonly RoundMark[],
  segments?: readonly SegmentMark[],
): Note[] {
  const backendHandoffIds = new Set(entries.filter((e) => e.kind === "handoff").map((e) => e.handoff.id));
  const backendRoundRunIds = new Set(entries.filter((e) => e.kind === "round_started" || e.kind === "round_ended").map((e) => e.run_id));
  const backendSegmentKeys = new Set(entries.filter((e) => e.kind === "segment_started" || e.kind === "segment_ended").map((e) => `${e.task_id}:${e.role}`));
  return [
    ...handoffs.filter((h) => !backendHandoffIds.has(h.id)),
    ...works,
    ...(rounds ?? []).filter((round) => !backendRoundRunIds.has(round.id)).map((round) => ({ ...round, round_id: round.id })),
    ...(segments ?? []).filter((segment) => !backendSegmentKeys.has(`${segment.id}:${segment.role}`)).map((segment) => ({ ...segment, segment_id: `${segment.id}:${segment.role}` })),
  ];
}

/** Stable React key for a merged timeline item or annotation. */
export function conversationItemKey(item: ConversationStreamEntry): string {
  if ("round_id" in item) return item.round_id;
  if ("segment_id" in item) return item.segment_id;
  if ("task_key" in item) return item.id;
  if (!("kind" in item)) return item.id;
  return entryKey(item);
}

/** Renders a single entry or run/segment divider row inside `ConversationStream`. */
export function ConversationItem({
  item,
  attempts,
  transcript,
  onJump,
  agent,
  agents,
  tree,
  rounds,
  onSendNow,
  onWithdraw,
}: {
  item: ConversationStreamEntry;
  attempts?: readonly NoticeEntry[];
  transcript: Transcript;
  onJump: (id: string) => void;
  agent: Agent;
  agents: Agent[];
  tree: RunDetail[];
  rounds?: readonly RoundMark[];
  onSendNow: (messageId: string) => Promise<unknown>;
  onWithdraw: (messageId: string) => Promise<unknown>;
}) {
  if ("round_id" in item) return <RoundDivider round={item} />;
  if ("segment_id" in item) return <SegmentDivider segment={item} />;
  if ("task_key" in item) return <HandoffLine handoff={item} agents={agents} />;
  if (!("kind" in item)) return <WorkNote work={item} runs={tree} />;
  if (item.kind === "receipt") {
    const receipt = receiptOf(transcript, item.message_id);
    return receipt ? <ReceiptRow receipt={receipt} pending={transcript.pending.includes(item.message_id)} agent={agent} tree={tree} onJump={onJump} onSendNow={onSendNow} onWithdraw={onWithdraw} /> : null;
  }
  if (item.kind === "approval") return <ApprovalRow entry={item} transcript={transcript} onJump={onJump} />;
  if (item.kind === "turn") {
    return <TurnRow turn={item} receipt={receiptOf(transcript, item.message_id)} agent={agent} agents={agents} tree={tree} onJump={onJump} />;
  }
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
  if (item.kind === "unattached_steer") return <div className="turn" data-entry={entryKey(item)}><SteerItem item={item} agents={agents} /></div>;
  if (item.kind === "notice") {
    return (
      <div data-entry={entryKey(item)}>
        {/* Keep every original scroll anchor when adjacent errors share one card. */}
        {attempts?.slice(1).map(attempt => <div key={entryKey(attempt)} data-entry={entryKey(attempt)} aria-hidden="true" />)}
        <TimelineNoticeRow notice={item} attempts={attempts} />
      </div>
    );
  }
  if (item.kind === "model_switch") {
    return (
      <div data-entry={entryKey(item)}>
        <SwitchNote change={item} />
      </div>
    );
  }
  if (item.kind === "handoff") {
    return (
      <div data-entry={entryKey(item)}>
        <HandoffLine handoff={item.handoff} agents={agents} />
      </div>
    );
  }
  if (item.kind === "round_started") {
    const mark = rounds?.find((round) => round.id === item.run_id);
    const detail = tree.find((entry) => entry.run.id === item.run_id);
    return (
      <div data-entry={entryKey(item)}>
        <RoundDivider round={{ id: item.run_id, n: item.round, title: item.title, status: mark?.status ?? detail?.run.status ?? "running", activity: mark?.activity ?? detail?.activity, at: item.at, edge: "start" }} />
      </div>
    );
  }
  if (item.kind === "round_ended") {
    return (
      <div data-entry={entryKey(item)}>
        <RoundDivider round={{ id: item.run_id, n: item.round, title: item.title, status: item.status, at: item.at, edge: "end" }} />
      </div>
    );
  }
  if (item.kind === "segment_started") {
    const role = item.role === "reviewer" ? "reviewer" : "worker";
    const detail = tree.find((entry) => entry.run.id === item.run_id);
    const task = detail?.tasks.find((task) => task.id === item.task_id);
    const word = task && detail ? taskWord(task, detail.tasks, detail.task_activity?.[task.id], detail.task_verification?.[task.id]) : activityWord(undefined);
    return (
      <div data-entry={entryKey(item)}>
        <SegmentDivider
          segment={{
            id: item.task_id,
            run_id: item.run_id,
            key: item.key,
            title: item.title,
            role,
            at: item.at,
            edge: "start",
            word,
          }}
        />
      </div>
    );
  }
  const role = item.role === "reviewer" ? "reviewer" : "worker";
  const ok = item.status === "merged" || item.status === "passed";
  return (
    <div data-entry={entryKey(item)}>
      <SegmentDivider
        segment={{
          id: item.task_id,
          run_id: item.run_id,
          key: item.key,
          title: item.title,
          role,
          at: item.at,
          edge: "end",
          word: {
            tone: ok ? "ok" : "back",
            word:
              item.status === "merged"
                ? "完成"
                : item.status === "passed"
                  ? "已通过"
                  : item.status === "failed"
                    ? "失败"
                    : "已结束",
            detail: "",
          },
        }}
      />
    </div>
  );
}
