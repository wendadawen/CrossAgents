// Hydrates the active Hub's saved tabs and serves browser requests on that activation.
import { useEffect, useLayoutEffect } from "react";
import { api } from "../../api";
import { useAgents } from "../../state/agents";
import { onHubEvent } from "../../hubEvents";
import { getBrowserBridge } from "../../lib/browserControl";
import { useLayout } from "../../state/panes";
import { browserScopeNow } from "../../state/paneStore";
import { serveBrowserRequest } from "./agentTools";
import { parseBrowserRequest } from "./requestModel";
import { hydrateBrowserTabs, syncBrowserOwner, syncBrowserOwners } from "./tabs";

export function BrowserHost() {
  const { scope } = useLayout();
  const agents = useAgents();

  useLayoutEffect(() => {
    if (!getBrowserBridge() || (!__MOCK__ && (!scope.hostId || scope.hostId === "unpaired"))) return;
    if (!agents.data) return;
    syncBrowserOwners(scope, new Set(agents.data.filter((a) => !a.archived_at).map((a) => a.id)));
    hydrateBrowserTabs(scope);
  }, [scope, agents.data]);

  useEffect(() => {
    if (!getBrowserBridge()) return;
    return onHubEvent((event) => {
      const activation = browserScopeNow();
      if (event.type === "agent.created" || event.type === "agent.updated") {
        const agent = event.data.agent;
        syncBrowserOwner(activation, agent.id, !agent.archived_at);
      } else if (event.type === "agent.removed") {
        syncBrowserOwner(activation, event.data.id, false);
      }
      const request = parseBrowserRequest(event);
      if (request) {
        void serveBrowserRequest(request, activation, {
          claim: api.browserClaim,
          postResult: api.browserResult,
        });
      }
    });
  }, []);

  return null;
}
