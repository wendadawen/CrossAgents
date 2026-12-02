// Page-level coordinator for built-in browser tabs: hydrates saved tabs, cleans up closed or
// orphaned tabs, and dispatches hub `browser.request` events plus `window.open` tab requests.

import { useEffect, useRef } from "react";
import { api } from "../../api";
import { useAgents } from "../../state/agents";
import { onHubEvent } from "../../hubEvents";
import { getBrowserBridge } from "../../lib/browserControl";
import { orphanTabs } from "../../lib/browserTabs";
import { isWebTab, type WebTab } from "../../state/paneTypes";
import { shutTab } from "../../state/paneTabs";
import { useLayout } from "../../state/panes";
import { webOwner, webUrl } from "../../state/paneStore";
import { serveBrowserRequest } from "./agentTools";
import { parseBrowserRequest } from "./model";
import { adoptTab, browserAvailable, closeBrowserTab, openBrowserUrl, syncClosedTabs } from "./store";

export function BrowserHost() {
  const { state } = useLayout();
  const docks = state.docks;
  const hydrated = useRef(false);

  useEffect(() => {
    if (hydrated.current) return;
    hydrated.current = true;
    for (const tab of [...docks.right.tabs, ...docks.bottom.tabs]) {
      if (!isWebTab(tab)) continue;
      const url = webUrl(tab);
      const owner = webOwner(tab);
      if (!url || !owner || !browserAvailable()) shutTab(tab);
      else adoptTab(tab, url, owner);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const agents = useAgents();
  useEffect(() => {
    if (!agents.data) return;
    const live = new Set(agents.data.filter((a) => !a.archived_at).map((a) => a.id));
    const orphans = orphanTabs(
      [...docks.right.tabs, ...docks.bottom.tabs],
      live,
      (t) => (isWebTab(t) ? webOwner(t) : undefined),
    );
    for (const tab of orphans) closeBrowserTab(tab as WebTab);
  }, [agents.data, docks]);

  useEffect(() => {
    syncClosedTabs(new Set<string>([...docks.right.tabs, ...docks.bottom.tabs]));
  }, [docks]);

  useEffect(() => {
    const browser = getBrowserBridge();
    if (!browser) return;
    const offRequest = onHubEvent((event) => {
      const request = parseBrowserRequest(event);
      if (request) {
        void serveBrowserRequest(request, {
          claim: api.browserClaim,
          postResult: api.browserResult,
        });
      }
    });
    const offOpen = browser.onOpenTab((url) => openBrowserUrl(url));
    return () => {
      offRequest();
      offOpen();
    };
  }, []);

  return null;
}
