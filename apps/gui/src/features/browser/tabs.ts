// Built-in tabs have one persisted owner and a live page for the current Hub activation.
import { OTHER_CONVERSATION, sameBrowserOwner, type BrowserOwner, type BrowserScope } from "../../lib/browserTabs";
import { dockOf, type DockId } from "../../lib/docks";
import { registerHostScoped } from "../../lib/hostScope";
import { browserScopeNow, docksNow, ownsWeb, registerWeb, removeWeb, viewerOwnerNow, webOwner, webUrl } from "../../state/paneStore";
import { isWebTab, webTab, type WebTab } from "../../state/paneTypes";
import { tabIdFromValue } from "./model";
import { isPageLive, pages, type Page } from "./pageState";
import { createPage, disposePage } from "./store";

registerHostScoped({
  onSwitch: () => {
    // A switch unloads the old Hub's pages. Its saved tabs remain with that Hub.
    for (const page of [...pages.values()]) {
      if (page.owner.scope !== browserScopeNow()) void disposePage(page).catch(console.warn);
    }
    liveOwners = null;
  },
});

let liveOwners: ReadonlySet<string> | null = null;

export function syncBrowserOwners(scope: BrowserScope, agents: ReadonlySet<string>) {
  if (scope !== browserScopeNow()) return;
  liveOwners = agents;
  const docks = docksNow();
  for (const tab of [...docks.right.tabs, ...docks.bottom.tabs]) {
    if (!isWebTab(tab)) continue;
    const agentId = webOwner(tab);
    if (agentId && !agents.has(agentId)) void closeOwnedTab(tab, { scope, agentId }).catch(console.warn);
  }
}

export function syncBrowserOwner(scope: BrowserScope, agentId: string, live: boolean) {
  if (scope !== browserScopeNow()) return;
  if (liveOwners) {
    const next = new Set(liveOwners);
    if (live) next.add(agentId);
    else next.delete(agentId);
    liveOwners = next;
  }
  if (live) return;
  const docks = docksNow();
  for (const tab of [...docks.right.tabs, ...docks.bottom.tabs]) {
    if (isWebTab(tab) && webOwner(tab) === agentId) void closeOwnedTab(tab, { scope, agentId }).catch(console.warn);
  }
}

function ownerIsLive(owner: BrowserOwner): boolean {
  return owner.scope === browserScopeNow() && !!owner.agentId && (!!owner.scope.hostId && owner.scope.hostId !== "unpaired" || __MOCK__) && (!liveOwners || liveOwners.has(owner.agentId));
}

function onPopup(opener: Page, url: string) {
  // The event arrives on the original native webview's channel, even in the background.
  if (!isPageLive(opener) || !ownerIsLive(opener.owner)) return;
  openBrowserTab({ url, owner: opener.owner, dock: dockOf(docksNow(), opener.tab) ?? undefined });
}

export function hydrateBrowserTabs(scope: BrowserScope) {
  if (scope !== browserScopeNow()) return;
  const docks = docksNow();
  for (const tab of [...docks.right.tabs, ...docks.bottom.tabs]) {
    if (!isWebTab(tab)) continue;
    const url = webUrl(tab);
    const agentId = webOwner(tab);
    if (!url || !agentId) continue;
    const id = tab.slice("web:".length);
    const current = pages.get(id);
    if (current && !isPageLive(current)) void disposePage(current).catch(console.warn);
    if (!pages.has(id)) createPage(id, url, { scope, agentId }, onPopup);
  }
}

export { isPageLive };

function getPage(value: unknown): Page | undefined {
  const id = tabIdFromValue(value);
  const page = id ? pages.get(id) : undefined;
  return page && isPageLive(page) ? page : undefined;
}

export const listOwnedPages = (owner: BrowserOwner): Page[] =>
  [...pages.values()].filter((p) => isPageLive(p) && sameBrowserOwner(p.owner, owner));

export function mustOwnedPage(value: unknown, tool: string, owner: BrowserOwner): Page {
  const page = getPage(value);
  if (page) {
    if (!sameBrowserOwner(page.owner, owner)) throw new Error(OTHER_CONVERSATION);
    return page;
  }
  const known = listOwnedPages(owner).map((p) => p.id).join("、");
  throw new Error(`${tool} 要一个已有的 tab（${value ? `没有 ${String(value)}` : "没给"}）；现在的标签：${known || "没有"}`);
}

function homeDock(owner: BrowserOwner): DockId {
  const docks = docksNow();
  const known = [...docks.right.tabs, ...docks.bottom.tabs].find((tab) => isWebTab(tab) && ownsWeb(tab, owner));
  return (known && dockOf(docks, known)) || "right";
}

export function openBrowserTab(
  opts: { url?: string; dock?: DockId; title?: string; focusBar?: boolean; owner?: BrowserOwner } = {},
): Page {
  const owner = opts.owner ?? viewerOwnerNow();
  if (!owner || !ownerIsLive(owner)) throw new Error("没有可用的对话，浏览器标签没有归属");
  const id = crypto.randomUUID();
  const tab = webTab(id);
  const url = opts.url ?? "about:blank";
  registerWeb(tab, url, owner, opts.dock ?? homeDock(owner));
  try {
    const page = createPage(id, url, owner, onPopup, opts.title);
    page.focusBar = !!opts.focusBar;
    return page;
  } catch (err) {
    void closeOwnedTab(tab, owner).catch(console.warn);
    throw err;
  }
}

export const newBrowserTab = (dock: DockId) => {
  if (viewerOwnerNow()) openBrowserTab({ dock, focusBar: true });
};

async function closeOwnedTab(tab: WebTab, owner: BrowserOwner) {
  if (!removeWeb(tab, owner)) return;
  const page = pages.get(tab.slice("web:".length));
  if (page && sameBrowserOwner(page.owner, owner)) await disposePage(page);
}

export function closeBrowserTab(tab: WebTab) {
  const viewer = viewerOwnerNow();
  if (viewer) void closeOwnedTab(tab, viewer).catch(console.warn);
}

export async function closeBrowserPage(page: Page) {
  if (isPageLive(page)) await closeOwnedTab(page.tab, page.owner);
}
