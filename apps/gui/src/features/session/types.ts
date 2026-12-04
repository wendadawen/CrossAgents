import type { ReactNode } from "react";
import type { AgentId } from "@bindings/AgentId";
import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { AgentExecution } from "@bindings/AgentExecution";
import type { Handoff } from "@bindings/Handoff";
import type { MessageId } from "@bindings/MessageId";
import type { RunStatus } from "@bindings/RunStatus";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { IconName } from "../../ui/Marks";
import type { SegmentMark } from "../../lib/segments";
import type { Word } from "../../lib/taskWord";
import type { WorkDecision } from "../../lib/workNotes";

/** One round of a work group, marked where it began in the continuous conversation. */
export type RoundMark = { id: string; n: number; title: string; status: RunStatus; activity?: ExecutionActivity; at: string };

/** One item a page adds to the header's more menu, after the conversation's own. */
export type HeaderMenuItem = {
  key: string;
  label: string;
  tip?: string;
  shortcut?: string;
  icon?: IconName;
  danger?: boolean;
  onPick: () => void;
};

/** What a page built on a conversation (a work group) adds to the conversation's own header. */
export type HeaderExtras = {
  title?: ReactNode;
  loadingTitle?: string;
  state?: { word: string; tone: string; detail?: string };
  pin?: string;
  menu?: HeaderMenuItem[];
  below?: ReactNode;
  sub?: ReactNode;
};

export type Execution = AgentExecution | null | undefined;

export type ViewToggle = {
  key: string;
  tip: string;
  icon: IconName;
  on: boolean;
  onPick: () => void;
};

export type ToolCall = Extract<TranscriptItem, { type: "tool_call" }>;

export type ToolDetailState = {
  step: ToolCall;
  loading: boolean;
  error?: string;
  retry: () => void;
};

export type ToolDetailHook = (agentId: AgentId, messageId: MessageId, step: ToolCall, enabled?: boolean) => ToolDetailState;

export type Note =
  | Handoff
  | WorkDecision
  | (RoundMark & { round_id: string })
  | (SegmentMark & { segment_id: string });

/** One row in RunSide's task list (tasks once created, else planned tasks waiting to start). */
export type Line = {
  key: string;
  title: string;
  word: Word;
  who?: import("@bindings/Agent").Agent;
  href?: string;
  tip: string;
};
