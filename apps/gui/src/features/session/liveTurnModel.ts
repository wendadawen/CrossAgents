import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { TaskVerification } from "@bindings/TaskVerification";
import type { TranscriptItem } from "@bindings/TranscriptItem";

function parseTs(value: string | number | null | undefined): number | undefined {
  if (typeof value === "number") return Number.isFinite(value) ? value : undefined;
  if (typeof value === "string" && value) {
    const parsed = Date.parse(value);
    return Number.isFinite(parsed) ? parsed : undefined;
  }
  return undefined;
}

/**
 * Server-authored quiet baseline timestamp: `last_output_at ?? started_at`, falling back to
 * module-level `pulses` in `activity.ts` only when absent (never component-local `Date.now()`).
 */
export function quietBaseline({
  lastOutputAt,
  since,
  pulseAt,
}: {
  lastOutputAt?: string | number | null;
  since?: string | number | null;
  pulseAt?: number;
}): number | undefined {
  return parseTs(lastOutputAt) ?? parseTs(since) ?? (pulseAt !== undefined && Number.isFinite(pulseAt) ? pulseAt : undefined);
}

export type LiveTurn = {
  /** The session, whose output speed the line shows when its driver reports tokens. */
  agentId?: string;
  /** The turn's start, ms. */
  since: number;
  /** When the turn last produced output or tool activity, ms. */
  lastOutputAt?: number;
  items: TranscriptItem[];
  /** The task this session works on for a run now, and the run's tasks for its progress. */
  task?: Task;
  run?: Run;
  siblings?: Task[];
  taskActivity?: Record<string, ExecutionActivity | undefined>;
  taskVerification?: TaskVerification;
};
