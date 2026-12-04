import { useEffect } from "react";
import { api } from "../api";
import { hubEventBus, onHubEvent } from "../hubEvents";
import { getActiveHostScopeId } from "../lib/hostScope";
import { createNoticeLookup, resolveTurnNotice } from "../lib/notify";
import { buildHash } from "../lib/routes";
import { sessionHref } from "../lib/text";
import { switchHostWithRoute } from "../lib/useHosts";
import { getCapabilities } from "../platform/capabilities";
import { notifyPlatform, onPlatformNoticeOpen } from "../platform/desktop";

/** The native shell displays verified Work Leader turn notices in the background. */
export function useSystemNotices() {
  useEffect(() => {
    let mounted = true;
    const noticeTargets = new Map<string, { host: string; href: string }>();
    let batch: { host: string; epoch: number; lookup: ReturnType<typeof createNoticeLookup> } | undefined;
    const offEvent = onHubEvent((event) => {
      if (event.type !== "agent.turn_completed" || !getCapabilities().notify) return;
      const { id, stop_reason } = event.data;
      if (stop_reason === "cancelled") return;
      const host = getActiveHostScopeId();
      const epoch = hubEventBus.getEpoch();
      const isCurrent = () => mounted && host === getActiveHostScopeId() && epoch === hubEventBus.getEpoch();
      // Roster identity and Work leadership are Hub facts. A React render or an older run
      // snapshot may still predate the agent's creation or Work binding. Completions received in
      // one synchronous SSE dispatch share those reads without reusing a prior in-flight roster.
      if (!batch || batch.host !== host || batch.epoch !== epoch) {
        const currentBatch = {
          host, epoch,
          lookup: createNoticeLookup(() => api.listAgents().then(r => r.agents), () => api.listWorks().then(r => r.works), isCurrent),
        };
        batch = currentBatch;
        queueMicrotask(() => { if (batch === currentBatch) batch = undefined; });
      }
      void resolveTurnNotice(id, stop_reason, batch.lookup).then(notice => {
        if (!notice || !isCurrent()) return;
        const { title, body, agentId, workId } = notice;
        noticeTargets.set(agentId, { host, href: `#${buildHash("work", workId)}` });
        notifyPlatform({ title, body, agentId });
      });
    });
    const offOpen = onPlatformNoticeOpen((agentId) => {
      const target = noticeTargets.get(agentId);
      const href = target?.href ?? sessionHref(agentId);
      const host = target?.host;
      if (host && host !== getActiveHostScopeId()) {
        void switchHostWithRoute(host, href).catch(console.warn);
      } else {
        window.location.hash = href;
      }
    });
    return () => {
      mounted = false;
      offEvent();
      offOpen?.();
    };
  }, []);
}
