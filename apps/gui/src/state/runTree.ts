import { useSyncExternalStore } from "react";
import type { RunDetail } from "@bindings/RunDetail";
import { ApiError, api } from "../api.ts";
import {
  HUB_KEYS,
  onHubReset,
  patchHubResource,
  peekHubResource,
  refreshHubResource,
  useSharedHubResource,
} from "./hubCacheStore.ts";
import { hubEventBus, onHubEvent, type HubEvent } from "../hubEvents.ts";
import { getActiveHostScopeId } from "../lib/hostScope.ts";
import { isRunActive } from "../lib/taskState.ts";

/** Runs shown in the sidebar, newest first. */
const SIDEBAR_RUNS = 12;
/** Runs whose sessions stay listed under them; finished runs fold theirs away. */
export const ACTIVE_RUN = ["planning", "awaiting_approval", "running", "paused"];
const RUN_TREE_KEY = "runTree";
const DEBOUNCE_MS = 250;
const MAX_WAIT_MS = 400;

/** These events can change live execution even while the lifecycle stays the same. */
function isExecutionEvent(e: HubEvent): boolean {
  return e.type === "agent.delivery_changed" || e.type === "agent.status_changed" || e.type === "agent.turn_completed" || e.type.startsWith("human.");
}

export function isRunTreeEvent(e: HubEvent): boolean {
  return e.type.startsWith("run.") || e.type === "work.updated" || e.type.startsWith("task.") || isExecutionEvent(e);
}

export function runIdFromEvent(e: HubEvent): string | undefined {
  switch (e.type) {
    case "run.created":
      return e.data.run.id;
    case "run.deleted":
      return e.data.run_id;
    case "run.landed":
    case "run.continuation_changed":
    case "run.status_changed":
    case "run.plan_submitted":
      return e.data.id;
    case "task.status_changed":
    case "task.handed_off":
    case "task.progress":
    case "task.checked":
    case "task.command":
      return e.data.run_id;
    default:
      return undefined;
  }
}

function recentOrActive<T>(rows: readonly T[], runOf: (row: T) => RunDetail["run"]): T[] {
  return rows.slice().sort((a, b) => runOf(b).created_at.localeCompare(runOf(a).created_at))
    .filter((row, index) => index < SIDEBAR_RUNS || isRunActive(runOf(row).status));
}

export function mergeRunDetail(list: readonly RunDetail[], detail: RunDetail): RunDetail[] {
  const idx = list.findIndex((d) => d.run.id === detail.run.id);
  const next = idx < 0 ? [detail, ...list] : list.map((d, i) => (i === idx ? detail : d));
  return recentOrActive(next, (detail) => detail.run);
}

/** A task event can retire the current evidence before its full RunDetail arrives. */
function withoutTaskVerification(detail: RunDetail, id: string): RunDetail {
  if (!detail.task_verification || !(id in detail.task_verification)) return detail;
  const taskVerification = { ...detail.task_verification };
  delete taskVerification[id];
  return { ...detail, task_verification: taskVerification };
}

export function foldRunTreeEvent(list: readonly RunDetail[], e: HubEvent): RunDetail[] {
  switch (e.type) {
    case "run.created":
      return list.some((d) => d.run.id === e.data.run.id)
        ? list.slice()
        : mergeRunDetail(list, { run: e.data.run, tasks: [] });
    case "run.deleted":
      return list.filter((d) => d.run.id !== e.data.run_id);
    case "run.status_changed":
      return list.map((d) =>
        d.run.id === e.data.id ? { ...d, run: { ...d.run, status: e.data.to, note: e.data.note, delivery: null, pending_since: null } } : d,
      );
    case "run.continuation_changed":
      return list.map((d) =>
        d.run.id === e.data.id ? { ...d, run: { ...d.run, continuation: e.data.state } } : d,
      );
    case "run.landed":
      return list.map((d) =>
        d.run.id === e.data.id ? { ...d, run: { ...d.run, landed: e.data.landing, delivery: null, pending_since: null } } : d,
      );
    case "task.status_changed":
      return list.map((d) =>
        d.run.id === e.data.run_id
          ? {
              ...withoutTaskVerification(d, e.data.id),
              tasks: d.tasks.map((t) =>
                t.id === e.data.id ? { ...t, status: e.data.to, assignee: e.data.assignee } : t,
              ),
            }
          : d,
      );
    case "task.checked":
    case "task.command":
    case "task.progress":
      return list.map(d => d.run.id === e.data.run_id ? withoutTaskVerification(d, e.data.id) : d);
    case "task.handed_off":
      return list.map(d => d.run.id === e.data.run_id ? withoutTaskVerification(d, e.data.handoff.task_id) : d);
    default:
      return list as RunDetail[];
  }
}

const pendingRunIds = new Set<string>();
const refreshGeneration = new Map<string, number>();
let refreshTimer: ReturnType<typeof setTimeout> | undefined;
let refreshDeadline: number | undefined;
let started = false;
let resetGeneration = 0;

function clearScheduled() {
  if (refreshTimer !== undefined) {
    clearTimeout(refreshTimer);
    refreshTimer = undefined;
  }
  refreshDeadline = undefined;
}

onHubReset(() => {
  resetGeneration += 1;
  clearScheduled();
  pendingRunIds.clear();
  refreshGeneration.clear();
  if (stoppingRuns.size > 0) {
    stoppingRuns.clear();
    emitStopping();
  }
});

async function flushPendingRuns() {
  clearScheduled();
  const ids = [...pendingRunIds];
  pendingRunIds.clear();
  if (ids.length === 0) return;
  const scopeHost = getActiveHostScopeId();
  const scopeEpoch = hubEventBus.getEpoch();
  const scopeGen = resetGeneration;
  const isSameScope = () =>
    getActiveHostScopeId() === scopeHost &&
    hubEventBus.getEpoch() === scopeEpoch &&
    resetGeneration === scopeGen;

  if (ids.length >= SIDEBAR_RUNS) {
    if (isSameScope()) await refreshHubResource(RUN_TREE_KEY);
    return;
  }
  await Promise.allSettled(
    ids.map(async (id) => {
      const generation = (refreshGeneration.get(id) ?? 0) + 1;
      refreshGeneration.set(id, generation);
      const isCurrent = () => isSameScope() && refreshGeneration.get(id) === generation;
      try {
        const detail = await api.getRun(id);
        if (!isCurrent()) return;
        patchHubResource<RunDetail[]>(RUN_TREE_KEY, (list) => (list ? mergeRunDetail(list, detail) : undefined));
      } catch (err) {
        if (!isCurrent()) return;
        if (err instanceof ApiError && err.status === 404) {
          patchHubResource<RunDetail[]>(RUN_TREE_KEY, (list) =>
            list ? list.filter((d) => d.run.id !== id) : undefined,
          );
        }
      }
    }),
  );
}

function scheduleRunRefresh(runId: string) {
  refreshGeneration.set(runId, (refreshGeneration.get(runId) ?? 0) + 1);
  pendingRunIds.add(runId);
  if (refreshTimer !== undefined) {
    clearTimeout(refreshTimer);
    refreshTimer = undefined;
  }
  const now = Date.now();
  if (refreshDeadline === undefined) refreshDeadline = now + MAX_WAIT_MS;
  const remaining = refreshDeadline - now;
  if (remaining <= 0) {
    void flushPendingRuns();
    return;
  }
  refreshTimer = setTimeout(() => void flushPendingRuns(), Math.min(DEBOUNCE_MS, remaining));
}

export function startRunTreeEvents() {
  if (started) return;
  started = true;
  onHubEvent((e) => {
    if (!isRunTreeEvent(e)) return;
    const current = peekHubResource<RunDetail[]>(RUN_TREE_KEY);
    if (!current) return;
    patchHubResource<RunDetail[]>(RUN_TREE_KEY, (list) => {
      if (!list) return undefined;
      const next = foldRunTreeEvent(list, e);
      return next === list ? undefined : next;
    });
    if (isExecutionEvent(e)) {
      for (const detail of current) {
        if (!isRunActive(detail.run.status)) continue;
        if (e.type === "agent.delivery_changed" || e.type === "agent.status_changed" || e.type === "agent.turn_completed") {
          const id = e.data.id;
          if (detail.run.planner !== id && !detail.tasks.some((t) => t.assignee === id || t.reviewer === id)) continue;
        }
        scheduleRunRefresh(detail.run.id);
      }
      return;
    }
    if (e.type === "work.updated") {
      void refreshHubResource(RUN_TREE_KEY);
      return;
    }
    if (e.type === "run.deleted") {
      pendingRunIds.delete(e.data.run_id);
      refreshGeneration.delete(e.data.run_id);
      return;
    }
    const runId = runIdFromEvent(e);
    if (!runId) {
      void refreshHubResource(RUN_TREE_KEY);
      return;
    }
    if (e.type === "run.created" || current.length < SIDEBAR_RUNS || current.some((d) => d.run.id === runId)) {
      scheduleRunRefresh(runId);
    }
  });
}

const stoppingRuns = new Set<string>();
const stoppingListeners = new Set<() => void>();
function emitStopping() {
  stoppingListeners.forEach((l) => l());
}

function subscribeStopping(listener: () => void) {
  stoppingListeners.add(listener);
  return () => stoppingListeners.delete(listener);
}

/** Whether a project run is currently being cancelled by user click. */
export function useStoppingRun(runId: string | undefined): boolean {
  return useSyncExternalStore(
    subscribeStopping,
    () => (runId ? stoppingRuns.has(runId) : false),
  );
}

/** Cancels an active project run immediately with shared optimistic stopping state. */
export async function stopProjectRun(runId: string): Promise<RunDetail> {
  const scopeHost = getActiveHostScopeId();
  const scopeEpoch = hubEventBus.getEpoch();
  const scopeGen = resetGeneration;
  stoppingRuns.add(runId);
  emitStopping();
  try {
    const detail = await api.cancelRun(runId);
    if (
      getActiveHostScopeId() === scopeHost &&
      hubEventBus.getEpoch() === scopeEpoch &&
      resetGeneration === scopeGen
    ) {
      patchHubResource<RunDetail[]>(RUN_TREE_KEY, (list) => (list ? mergeRunDetail(list, detail) : undefined));
      void refreshHubResource(HUB_KEYS.works);
    }
    return detail;
  } finally {
    if (stoppingRuns.delete(runId)) emitStopping();
  }
}

/** Recent runs with their tasks, for grouping sessions by run and for what waits for the person. */
export function useRunTree() {
  startRunTreeEvents();
  return useSharedHubResource(
    RUN_TREE_KEY,
    async () => {
      const { runs } = await api.listRuns();
      const recent = recentOrActive(runs, (run) => run);
      return Promise.all(recent.map((r) => api.getRun(r.id)));
    },
    // Targeted per-run refreshes are handled by `startRunTreeEvents` above.
    () => false,
    { pinned: true },
  );
}

/**
 * Every run `agent` leads, with its tasks, however old: a lead's conversation shows their
 * handoffs, which must not depend on how many runs the sidebar lists.
 */
export function useRunsLedBy(agent: string | undefined) {
  return useSharedHubResource(
    agent ? `runsLed:${agent}` : null,
    async () => {
      if (!agent) return [];
      const { runs } = await api.listRuns();
      return Promise.all(runs.filter((r) => r.planner === agent).map((r) => api.getRun(r.id)));
    },
    (e) => isRunTreeEvent(e),
  );
}
