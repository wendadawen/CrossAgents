// Lazily fetches and caches omitted `output`/`detail` payloads for `slim=true` tool calls.

import { useCallback, useEffect, useState } from "react";
import type { AgentId } from "@bindings/AgentId";
import type { MessageId } from "@bindings/MessageId";
import type { ToolCallDetailResponse } from "@bindings/ToolCallDetailResponse";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import { api, errorText } from "../api";
import { onHubReset } from "../state/hubCacheStore";

type ToolCall = Extract<TranscriptItem, { type: "tool_call" }>;

const toolDetailCache = new Map<string, ToolCallDetailResponse>();
const toolDetailInflight = new Map<string, Promise<ToolCallDetailResponse>>();
onHubReset(() => {
  toolDetailCache.clear();
  toolDetailInflight.clear();
});

export function toolCallNeedsDetail(step: ToolCall): boolean {
  const flagged = Boolean(step.has_detail || (step as { truncated?: boolean }).truncated);
  return flagged && !step.detail && !step.output;
}

function toolCallKey(agentId: AgentId, messageId: MessageId, toolCallId: string): string {
  return JSON.stringify([agentId, messageId, toolCallId]);
}

/** Loads one turn's tool payload, sharing only requests for the same identity. */
export function loadToolCallDetail(agentId: AgentId, messageId: MessageId, toolCallId: string): Promise<ToolCallDetailResponse> {
  const cacheKey = toolCallKey(agentId, messageId, toolCallId);
  const cached = toolDetailCache.get(cacheKey);
  if (cached) return Promise.resolve(cached);
  const inflight = toolDetailInflight.get(cacheKey);
  if (inflight) return inflight;
  const req: Promise<ToolCallDetailResponse> = api.toolCallDetail(agentId, messageId, toolCallId).then(
    (res) => {
      if (toolDetailInflight.get(cacheKey) !== req) throw new Error("工具详情请求已失效");
      toolDetailInflight.delete(cacheKey);
      if (res.message_id !== messageId || res.tool_call_id !== toolCallId) {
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
  const cacheKey = toolCallKey(agentId, messageId, step.tool_call_id);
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
    loadToolCallDetail(agentId, messageId, step.tool_call_id).then(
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
  }, [needs, agentId, messageId, step.tool_call_id, cacheKey, attempt]);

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
