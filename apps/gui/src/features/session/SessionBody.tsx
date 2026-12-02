import type { ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { RunDetail } from "@bindings/RunDetail";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { LiveTurn } from "../../liveTurn";
import type { SegmentMark } from "../../lib/segments";
import { workDecisions } from "../../lib/workNotes";
import { WorkContext } from "./ConversationNotes";
import { ConversationStream } from "./ConversationStream";
import { Sending, type OutgoingSummary } from "./LiveStatus";
import { handoffsOf } from "./model";
import { LiveInfo } from "./sessionContext";
import type { Execution, RoundMark } from "./types";

/** Main body of the conversation pane: lead note, unified timeline stream, outgoing messages, and footer slots. */
export function SessionBody({
  agent,
  narrow,
  led,
  execution,
  live,
  entries,
  hasMore,
  olderCount,
  fetchEarlier,
  questionItems,
  everyone,
  runs,
  top,
  bottom,
  rounds,
  segments,
  focusMessageId,
  focusSegment,
  outgoing,
  onSendNow,
  onWithdraw,
  onRetryOutbox,
  onDismissOutbox,
}: {
  agent: Agent;
  narrow: boolean;
  led: RunDetail[];
  execution?: Execution;
  live?: LiveTurn;
  entries: TimelineEntry[];
  hasMore: boolean;
  olderCount: number;
  fetchEarlier: (all?: boolean) => Promise<TimelineEntry[]>;
  questionItems: HumanItem[];
  everyone: Agent[];
  runs: RunDetail[];
  top?: ReactNode;
  bottom?: ReactNode;
  rounds?: RoundMark[];
  segments: SegmentMark[];
  focusMessageId?: string;
  focusSegment?: string;
  outgoing: OutgoingSummary[];
  onSendNow: (messageId: string) => Promise<unknown>;
  onWithdraw: (messageId: string) => Promise<unknown>;
  onRetryOutbox: (key: number) => void;
  onDismissOutbox: (key: number) => void;
}) {
  return (
    <>
      {!narrow && <WorkContext led={led} execution={execution} />}
      <LiveInfo.Provider value={live}>
        <ConversationStream
          key={agent.id}
          agent={agent}
          entries={entries}
          hasMore={hasMore}
          olderCount={olderCount}
          fetchEarlier={fetchEarlier}
          handoffs={handoffsOf(led)}
          works={workDecisions(questionItems, agent.id)}
          agents={everyone}
          tree={runs}
          top={top}
          rounds={rounds}
          segments={segments}
          focusMessageId={focusMessageId}
          focusSegment={focusSegment}
          onSendNow={onSendNow}
          onWithdraw={onWithdraw}
        >
          {outgoing.map((m) => (
            <Sending key={m.key} message={m} agent={agent} onRetry={onRetryOutbox} onDismiss={onDismissOutbox} />
          ))}
          {bottom}
        </ConversationStream>
      </LiveInfo.Provider>
    </>
  );
}
