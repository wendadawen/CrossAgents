import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import { api, errorText } from "../../api";

/** Why 压缩上下文 cannot start now, in the words on screen; undefined when it can. */
export function compactBlocked(agent: Agent): string | undefined {
  if (agent.status === "running") return "正在回复";
  if (agent.status === "starting") return "正在启动";
  return undefined;
}

/** Compacting a conversation: busy while the hub works, and its own words when it refuses. */
export function useCompact(agent: Agent) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const blocked = compactBlocked(agent);

  async function compact() {
    if (blocked || busy) return;
    setBusy(true);
    setError(undefined);
    try {
      await api.compactAgent(agent.id);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return { busy, error, blocked, compact };
}
