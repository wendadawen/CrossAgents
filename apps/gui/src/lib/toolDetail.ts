// Lazily fetches and caches omitted `output`/`detail` payloads for `slim=true` tool calls.

import { useCallback, useEffect, useState } from "react";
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

function loadToolCallDetail(agentId: string, toolCallId: string): Promise<ToolCallDetailResponse> {
  const cacheKey = `${agentId}\u0000${toolCallId}`;
  const cached = toolDetailCache.get(cacheKey);
  if (cached) return Promise.resolve(cached);
  const inflight = toolDetailInflight.get(cacheKey);
  if (inflight) return inflight;
  const req = api.toolCallDetail(agentId, toolCallId).then(
    (res) => {
      toolDetailInflight.delete(cacheKey);
      toolDetailCache.set(cacheKey, res);
      if (toolDetailCache.size > 500) {
        const oldest = toolDetailCache.keys().next().value;
        if (oldest !== undefined) toolDetailCache.delete(oldest);
      }
      return res;
    },
    (err) => {
      toolDetailInflight.delete(cacheKey);
      throw err;
    },
  );
  toolDetailInflight.set(cacheKey, req);
  return req;
}

/** Lazily loads and caches omitted `output`/`detail` for a `slim=true` tool call when expanded. */
export function useToolCallDetail(
  agentId: string | undefined,
  step: ToolCall,
  enabled = true,
): { step: ToolCall; loading: boolean; error?: string; retry: () => void } {
  const cacheKey = agentId ? `${agentId}\u0000${step.tool_call_id}` : "";
  const needs = Boolean(enabled && agentId && toolCallNeedsDetail(step));
  const [fetched, setFetched] = useState<ToolCallDetailResponse | undefined>(() =>
    cacheKey ? toolDetailCache.get(cacheKey) : undefined,
  );
  const [loading, setLoading] = useState<boolean>(() => needs && !fetched);
  const [error, setError] = useState<string>();
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (!needs || !agentId) {
      setLoading(false);
      return;
    }
    const cached = toolDetailCache.get(cacheKey);
    if (cached) {
      setFetched(cached);
      setLoading(false);
      setError(undefined);
      return;
    }
    let alive = true;
    setLoading(true);
    setError(undefined);
    loadToolCallDetail(agentId, step.tool_call_id).then(
      (res) => {
        if (!alive) return;
        setFetched(res);
        setLoading(false);
      },
      (err) => {
        if (!alive) return;
        setError(errorText(err));
        setLoading(false);
      },
    );
    return () => {
      alive = false;
    };
  }, [needs, agentId, step.tool_call_id, cacheKey, attempt]);

  const retry = useCallback(() => setAttempt((n) => n + 1), []);
  if (!fetched) return { step, loading, error, retry };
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
