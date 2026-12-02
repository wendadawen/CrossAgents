// Tab creation, lookup, ownership, and disposal helpers for built-in browser tabs.
import { ownedBy, refusal } from "../../lib/browserTabs";
import { dockOf, type DockId } from "../../lib/docks";
import { docksNow, viewerNow } from "../../state/paneStore";
import { placeTab } from "../../state/paneTabs";
import { isWebTab, type WebTab } from "../../state/paneTypes";
import { browserUrl, tabIdFromValue } from "./model";
import { pages, type Page } from "./pageState";
import { createPage, disposePage } from "./store";

export function adoptTab(tab: WebTab, url: string, owner: string): Page {
  const id = tab.slice("web:".length);
  return pages.get(id) ?? createPage(id, url, owner);
}

export function syncClosedTabs(liveTabs: ReadonlySet<string>) {
  for (const page of [...pages.values()]) {
    if (!liveTabs.has(page.tab)) disposePage(page);
  }
}

export const isPageLive = (page: Page): boolean => pages.get(page.id) === page;

export function getPage(value: unknown): Page | undefined {
  const id = tabIdFromValue(value);
  return id ? pages.get(id) : undefined;
}

export const listOwnedPages = (agentId: string): Page[] =>
  [...pages.values()].filter((p) => ownedBy(p.owner, agentId));

export function mustOwnedPage(value: unknown, tool: string, agentId: string): Page {
  const page = getPage(value);
  if (page) {
    const no = refusal(page.owner, agentId);
    if (no) throw new Error(no);
    return page;
  }
  const known = listOwnedPages(agentId).map((p) => p.id).join("、");
  throw new Error(`${tool} 要一个已有的 tab（${value ? `没有 ${String(value)}` : "没给"}）；现在的标签：${known || "没有"}`);
}

function homeDock(): DockId {
  const docks = docksNow();
  const known = [...docks.right.tabs, ...docks.bottom.tabs].find(isWebTab);
  return (known && dockOf(docks, known)) || "right";
}

export function openBrowserTab(
  opts: { url?: string; dock?: DockId; title?: string; focusBar?: boolean; owner?: string } = {},
): Page {
  const owner = opts.owner ?? viewerNow();
  if (!owner) throw new Error("没有打开的对话，浏览器标签没有归属");
  const page = createPage(crypto.randomUUID().slice(0, 8), opts.url ?? "about:blank", owner, opts.title);
  page.focusBar = !!opts.focusBar;
  placeTab(page.tab, opts.dock ?? homeDock());
  return page;
}

export const newBrowserTab = (dock: DockId) => openBrowserTab({ dock, focusBar: true });

export const openBrowserUrl = (url: string, dock?: DockId) => {
  if (viewerNow()) openBrowserTab({ url: browserUrl(url) ?? url, dock });
};

export function closeBrowserTab(tab: WebTab) {
  const page = getPage(tab);
  if (page) disposePage(page);
}
