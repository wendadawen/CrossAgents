import type { RosterEntry } from "@bindings/RosterEntry";
import type { AgentCommandsResponse } from "@bindings/AgentCommandsResponse";
import type { AgentExecution } from "@bindings/AgentExecution";
import type { BackgroundResponse } from "@bindings/BackgroundResponse";
import type { Device } from "@bindings/Device";
import type { EgressCandidate } from "@bindings/EgressCandidate";
import type { HumanItem } from "@bindings/HumanItem";
import type { Note } from "@bindings/Note";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { QuotaResponse } from "@bindings/QuotaResponse";
import type { ResumeCommandResponse } from "@bindings/ResumeCommandResponse";
import type { RunDetail } from "@bindings/RunDetail";
import type { SessionCandidate } from "@bindings/SessionCandidate";
import type { Transcript } from "@bindings/Transcript";
import type { Work } from "@bindings/Work";
import type { LocalHubStatus, RemoteClientSnapshot, UpdateState } from "../bridge";
import type { HubEvent } from "../hubEvents";
import { turnStat } from "../lib/diff";
import type { MockConnectionOptions } from "./mockConnection";

type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never;
export type Payload = DistributiveOmit<HubEvent, "seq" | "id" | "ts" | "schema">;

export type MockState = {
  agents: RosterEntry[];
  agentCommands?: Record<string, AgentCommandsResponse>;
  runs: RunDetail[];
  works?: Work[];
  transcripts: Map<string, Transcript>;
  diffs: Map<string, string>;
  taskDiffs: Map<string, string>;
  runDiffs: Map<string, string>;
  files: Map<string, { mime: string; data: string }>;
  questions: HumanItem[];
  notes: Note[];
  background?: BackgroundResponse;
  quota: QuotaResponse;
  network?: { default_proxy?: string; cn_guard_providers?: string[]; extra_candidates?: EgressCandidate[] };
  devices?: Device[];
  revokeForbidden?: string;
  plugins: PluginInfo[];
  api?: string;
  features?: string[] | null;
  version?: string;
  forbidden?: Partial<Record<string, string>>;
  executions?: Record<string, AgentExecution>;
  resume?: Record<string, ResumeCommandResponse>;
  sessions?: SessionCandidate[];
  remote?: { phase: RemoteClientSnapshot["phase"]; detail: string };
  update?: UpdateState;
  localHub?: LocalHubStatus;
  connection?: MockConnectionOptions;
  link?: { enabled?: boolean; startMs?: number; stuck?: boolean; proxy?: string };
  browserDelay?: number;
};

export function emptyState(): MockState {
  return {
    agents: [], runs: [], transcripts: new Map(), diffs: new Map(), taskDiffs: new Map(), runDiffs: new Map(),
    files: new Map(), questions: [], notes: [],
    quota: { accounts: [], providers: ["claude", "codex", "codebuddy", "cursor", "antigravity"] },
    plugins: [],
  };
}

export function recordDiff(state: MockState, messageId: string, diff: string | undefined) {
  if (diff && turnStat(diff)) state.diffs.set(messageId, diff);
}
