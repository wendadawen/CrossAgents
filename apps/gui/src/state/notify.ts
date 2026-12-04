import { useEffect } from "react";
import { api } from "../api";
import { hubEventBus, onHubEvent } from "../hubEvents";
import { getActiveHostScopeId } from "../lib/hostScope";
import { resolveTurnNotice } from "../lib/notify";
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
    const offEvent = onHubEvent((event) => {
      if (event.type !== "agent.turn_completed" || !getCapabilities().notify) return;
      const { id, stop_reason } = event.data;
      const host = getActiveHostScopeId();
      const epoch = hubEventBus.getEpoch();
      const isCurrent = () => mounted && host === getActiveHostScopeId() && epoch === hubEventBus.getEpoch();
      // Roster identity and Work leadership are Hub facts. A React render or an older run
      // snapshot may still predate the agent's creation or Work binding.
      void resolveTurnNotice(id, stop_reason, {
        agent: async (agentId) => {
          const { agents } = await api.listAgents();
          return isCurrent() ? agents.find(agent => agent.id === agentId) : undefined;
        },
        work: async (workId) => {
          if (!isCurrent()) return undefined;
          const { works } = await api.listWorks();
          return isCurrent() ? works.find(work => work.id === workId) : undefined;
        },
      }).then(notice => {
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
