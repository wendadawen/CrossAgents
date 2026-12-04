import { useMemo, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { RunDetail } from "@bindings/RunDetail";
import type { Transcript } from "@bindings/Transcript";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { SegmentMark } from "../../lib/segments";
import { entryAt, entryKey, receiptOf } from "../../lib/transcriptFold";
import { isPerson } from "../../lib/conversation";
import type { WorkDecision } from "../../lib/workNotes";
import { AgentImageContext, FileScopeProvider, useFileScope } from "../../ui/Prose";
import { ScrollThumb } from "../../shell/scrollthumb";
import { ConversationItem, conversationItemKey, mergeStreamNotes } from "./ConversationItem";
import { groupTimelineNotices } from "./TimelineNoticeModel";
import { ConversationEmpty, type RoundMark } from "./ConversationNotes";
import { TurnMap, type MapEntry } from "./TurnMap";
import { byTime } from "./model";
import { useConversationScroll } from "./scrollConversation";
import { CwdContext } from "./sessionContext";
import msgStyles from "./SessionMessage.module.css";
import sl from "./StreamLayout.module.css";

/**
 * Renders the paged conversation, timeline notices, and run annotations on one scrollport.
 */
export function ConversationStream({
  agent,
  transcript,
  handoffs,
  works = [],
  agents,
  members,
  tree,
  top,
  rounds,
  segments,
  focusMessageId,
  focusSegment,
  hasMore = false,
  olderCount = 0,
  fetchEarlier,
  onSendNow,
  onWithdraw,
  children,
}: {
  agent: Agent;
  transcript: Transcript;
  hasMore?: boolean;
  olderCount?: number;
  fetchEarlier?: (all?: boolean) => Promise<TimelineEntry[]>;
  handoffs: Handoff[];
  works?: WorkDecision[];
  agents: Agent[];
  members?: Set<string>;
  tree: RunDetail[];
  top?: ReactNode;
  rounds?: RoundMark[];
  segments?: SegmentMark[];
  focusMessageId?: string;
  focusSegment?: string;
  onSendNow: (messageId: string) => Promise<unknown>;
  onWithdraw: (messageId: string) => Promise<unknown>;
  children?: ReactNode;
}) {
  const rawEntries = transcript.entries;
  const active = transcript.active_turn;
  const streamEntries = useMemo<TimelineEntry[]>(() => active && !rawEntries.some((entry) => entry.seq === active.seq)
    ? [...rawEntries, { kind: "turn" as const, ...active }].sort((a, b) => a.seq - b.seq) : rawEntries, [active, rawEntries]);
  const { ref, innerRef, entries, first, visible, fetching, loadEarlier, jumpTo,
    onScroll, onScrollEnd, onPointerDown, onWheel, onTouchStart, onTouchMove, onTouchEnd, onKeyDown } =
    useConversationScroll({ agentId: agent.id, rawEntries: streamEntries, hasMore, fetchEarlier, focusMessageId, focusSegment, segments });
  const outerScope = useFileScope();
  const fileScope = useMemo(() => outerScope ?? { kind: "agent" as const, agent: agent.id }, [outerScope, agent.id]);
  const mapEntries = useMemo<MapEntry[]>(() => entries.flatMap((entry) => {
    if (entry.kind !== "receipt") return [];
    const receipt = receiptOf(transcript, entry.message_id);
    return receipt && isPerson(receipt.from) ? [{ id: entryKey(entry), text: receipt.input }] : [];
  }), [entries, transcript]);
  const notes = useMemo(
    () => mergeStreamNotes(entries, handoffs, works, rounds, segments),
    [entries, handoffs, works, rounds, segments],
  );

  // Never pile pre-page annotations above `visible[0]` when server pagination (`hasMore`) is active.
  const floorAt = (first > 0 || hasMore) && visible[0] ? entryAt(visible[0]) : undefined;
  const shownNotes = floorAt ? notes.filter((note) => note.at >= floorAt) : notes;

  return (
    <div className={sl.convoWrap} data-convo-wrap="" onPointerDownCapture={onPointerDown}>
      <div
        className={`convo ${sl.convo}`}
        role="log"
        tabIndex={0}
        aria-busy={fetching === "loading"}
        ref={ref}
        onScrollEnd={onScrollEnd}
        onScroll={onScroll}
        onWheel={onWheel}
        onTouchStart={onTouchStart}
        onTouchMove={onTouchMove}
        onTouchEnd={onTouchEnd}
        onTouchCancel={onTouchEnd}
        onKeyDown={onKeyDown}
      >
        <div className={sl.convoInner} ref={innerRef}>
          {top}
          {(first > 0 || hasMore) && (
            <button
              type="button"
              className={`ghost small ${msgStyles.conversationEarlier}`}
              onClick={() => loadEarlier(true)}
              disabled={fetching === "loading"}
            >
              {fetching === "loading"
                ? "正在加载更早的消息…"
                : fetching === "failed"
                  ? "没能加载更早的消息，点这里重试"
                  : `加载更早的消息（还有 ${first + olderCount} 条）`}
            </button>
          )}
          {entries.length === 0 && !top && <ConversationEmpty agent={agent} members={members} />}
          <FileScopeProvider value={fileScope}>
            <AgentImageContext.Provider value={agent.id}>
              <CwdContext.Provider value={agent.cwd}>
                {groupTimelineNotices(byTime(visible, shownNotes)).map(({ item, attempts }) => (
                  <ConversationItem
                    key={conversationItemKey(item)}
                    item={item}
                    attempts={attempts}
                    transcript={transcript}
                    onJump={jumpTo}
                    agent={agent}
                    agents={agents}
                    tree={tree}
                    rounds={rounds}
                    onSendNow={onSendNow}
                    onWithdraw={onWithdraw}
                  />
                ))}
              </CwdContext.Provider>
            </AgentImageContext.Provider>
          </FileScopeProvider>
          {children}
        </div>
      </div>
      <ScrollThumb scroller={ref} />
      <TurnMap scroller={ref} entries={mapEntries} onJump={jumpTo} />
    </div>
  );
}
