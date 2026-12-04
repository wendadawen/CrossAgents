// Lazily fetches and caches omitted `output`/`detail` payloads for `slim=true` tool calls.

import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import type { AgentId } from "@bindings/AgentId";
import type { MessageId } from "@bindings/MessageId";
import type { ToolCallDetailResponse } from "@bindings/ToolCallDetailResponse";
import { sameToolKey, sameToolLifecycle, toolLifecycleString, toolKeyString, toolCallNeedsDetail, type ToolCall } from "./toolcall.ts";
import { api, errorText } from "../api";
import { onHubReset } from "../state/hubCacheStore";
import { onHubEvent } from "../hubEvents";
export { toolCallNeedsDetail } from "./toolcall.ts";

const toolDetailCache = new Map<string, ToolCallDetailResponse>();
const toolDetailInflight = new Map<string, Promise<ToolCallDetailResponse>>();
// An observation may add payload without changing the lifecycle. Invalidate the
// lazy payload for that exact key before the next snapshot renders.
const versions = new Map<string, number>();
const listeners = new Set<() => void>();
let revision = 0;
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
onHubEvent(event => {
  if (event.type !== "agent.tool_observed" || event.data.id !== event.data.key.agent_id) return;
  const identity = toolKeyString(event.data.key);
  if (!versions.has(identity)) return;
  versions.set(identity, ++revision);
  for (const listener of listeners) listener();
});
onHubReset(() => {
  toolDetailCache.clear();
  toolDetailInflight.clear();
  versions.clear();
  revision++;
  for (const listener of listeners) listener();
});

function detailCacheKey(agentId: AgentId, messageId: MessageId, call: ToolCall): string {
  const identity = call.key ? toolKeyString(call.key) : undefined;
  const version = identity ? versions.get(identity) ?? revision : revision;
  return JSON.stringify([identity ?? [agentId, messageId, call.tool_call_id], toolLifecycleString(call.lifecycle), version]);
}

/** Loads one turn's tool payload, sharing only requests for the same identity. */
export function loadToolCallDetail(agentId: AgentId, messageId: MessageId, call: ToolCall): Promise<ToolCallDetailResponse> {
  const toolCallId = call.tool_call_id;
  if (call.key && (call.key.agent_id !== agentId || call.key.message_id !== messageId)) {
    return Promise.reject(new Error("工具详情与当前调用不匹配"));
  }
  if (call.key) {
    const identity = toolKeyString(call.key);
    if (!versions.has(identity)) {
      if (versions.size >= 500) {
        const oldest = versions.keys().next().value;
        if (oldest !== undefined) versions.delete(oldest);
        revision++;
      }
      versions.set(identity, revision);
    }
  }
  const cacheKey = detailCacheKey(agentId, messageId, call);
  const cached = toolDetailCache.get(cacheKey);
  if (cached) return Promise.resolve(cached);
  const inflight = toolDetailInflight.get(cacheKey);
  if (inflight) return inflight;
  const req: Promise<ToolCallDetailResponse> = api.toolCallDetail(agentId, messageId, toolCallId).then(
    (res) => {
      if (toolDetailInflight.get(cacheKey) !== req) throw new Error("工具详情请求已失效");
      toolDetailInflight.delete(cacheKey);
      if (cacheKey !== detailCacheKey(agentId, messageId, call)) throw new Error("工具详情请求已失效");
      if (res.message_id !== messageId || res.tool_call_id !== toolCallId ||
          (call.key ? !sameToolKey(call.key, res.key) : res.key !== null) ||
          !sameToolLifecycle(call.lifecycle, res.lifecycle)) {
        throw new Error("工具详情与当前调用不匹配");
      }
      toolDetailCache.set(cacheKey, res);
      if (toolDetailCache.size > 500) {
        const oldest = toolDetailCache.keys().next().value;
        if (oldest !== undefined) toolDetailCache.delete(oldest);
      }
      return res;
    },
    (err) => {
      if (toolDetailInflight.get(cacheKey) === req) toolDetailInflight.delete(cacheKey);
      throw err;
    },
  );
  toolDetailInflight.set(cacheKey, req);
  return req;
}

/** Lazily loads and caches omitted `output`/`detail` for a `slim=true` tool call when expanded. */
export function useToolCallDetail(
  agentId: AgentId,
  messageId: MessageId,
  step: ToolCall,
  enabled = true,
): { step: ToolCall; loading: boolean; error?: string; retry: () => void } {
  const cacheKey = useSyncExternalStore(subscribe, () => detailCacheKey(agentId, messageId, step));
  const needs = enabled && toolCallNeedsDetail(step);
  const [load, setLoad] = useState<{ key: string; response?: ToolCallDetailResponse; error?: string }>();
  const [attempt, setAttempt] = useState(0);
  const currentLoad = load?.key === cacheKey ? load : undefined;
  const fetched = needs ? currentLoad?.response ?? toolDetailCache.get(cacheKey) : undefined;
  const error = needs ? currentLoad?.error : undefined;

  useEffect(() => {
    if (!needs || toolDetailCache.has(cacheKey)) return;
    let alive = true;
    setLoad({ key: cacheKey });
    loadToolCallDetail(agentId, messageId, step).then(
      (res) => {
        if (!alive) return;
        setLoad({ key: cacheKey, response: res });
      },
      (err) => {
        if (!alive) return;
        setLoad({ key: cacheKey, error: errorText(err) });
      },
    );
    return () => {
      alive = false;
    };
  }, [needs, agentId, messageId, step, cacheKey, attempt]);

  const retry = useCallback(() => setAttempt((n) => n + 1), []);
  if (!fetched) return { step, loading: needs && !error, error, retry };
  return {
    step: {
      ...step,
      output: fetched.output ?? step.output,
      detail: fetched.detail ?? step.detail,
      has_detail: false,
    },
    loading: false,
    error: undefined,
    retry,
  };
}
