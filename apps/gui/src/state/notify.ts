import { useEffect } from "react";
import { api } from "../api";
import { hubEventBus, onHubEvent } from "../hubEvents";
import { getActiveHostScopeId } from "../lib/hostScope";
import { resolveTurnNotice } from "../lib/notify";
import { sessionHref } from "../lib/text";
import { switchHostWithRoute } from "../lib/useHosts";
import { getCapabilities } from "../platform/capabilities";
import { notifyPlatform, onPlatformNoticeOpen } from "../platform/desktop";

/** The native shell displays turn notices when the window is in the background. */
export function useSystemNotices() {
  useEffect(() => {
    let mounted = true;
    const noticeHosts = new Map<string, string>();
    const offEvent = onHubEvent((event) => {
      if (event.type !== "agent.turn_completed" || !getCapabilities().notify) return;
      const { id, stop_reason } = event.data;
      const host = getActiveHostScopeId();
      const epoch = hubEventBus.getEpoch();
      const isCurrent = () => mounted && host === getActiveHostScopeId() && epoch === hubEventBus.getEpoch();
      // Roster identity and live claims are Hub projections. A React render or an older run
      // snapshot may still predate the agent's creation, Work binding or claim change.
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
        noticeHosts.set(id, host);
        notifyPlatform(notice);
      });
    });
    const offOpen = onPlatformNoticeOpen((agentId) => {
      const href = sessionHref(agentId);
      const host = noticeHosts.get(agentId);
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
