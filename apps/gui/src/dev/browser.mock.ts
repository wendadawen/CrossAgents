// Compact `window.crossagents.browser` mock for `preview:mock`.
import type { BrowserBridge, BrowserConsoleEntry } from "../browserBridge";
import type { WebTab } from "../state/paneTypes";
type MockPage = { url: string; title: string; lines: string[] };
export type MockBrowser = BrowserBridge & {
  attach(tab: WebTab, url: string): number;
  page(tab: WebTab): MockPage | undefined;
  navigate(tab: WebTab, action: "back" | "forward" | "reload" | { url: string }): void;
  close(tab: WebTab): void;
};

const SHOT = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

function pageFor(url: string): MockPage {
  if (!url || url === "about:blank") return { url: "about:blank", title: "", lines: [] };
  try {
    const parsed = new URL(url);
    return { url, title: parsed.host || url, lines: [`${parsed.host || url}（预览模式）`] };
  } catch {
    return { url, title: url, lines: ["预览模式示例页面"] };
  }
}

export function createMockBrowser(opts: { delay?: number } = {}): MockBrowser {
  const tabs = new Map<WebTab, MockPage>();
  const ids = new Map<number, WebTab>();
  const logs = new Map<WebTab, BrowserConsoleEntry[]>();
  let next = 7100;
  const tabOf = (wcId: number) => {
    const tab = ids.get(wcId);
    const page = tab ? tabs.get(tab) : undefined;
    if (!tab || !page) throw new Error("没有这个浏览器标签");
    return { tab, page };
  };
  const wait = () => (opts.delay ? new Promise((r) => setTimeout(r, opts.delay)) : Promise.resolve());
  const snapshotText = (p: MockPage) => [`页面：${p.title}`, `地址：${p.url}`, ...p.lines.map((l, i) => `[ref=${i + 1}] ${l}`)].join("\n");

  return {
    attach(tab, url) {
      if (!tabs.has(tab)) tabs.set(tab, pageFor(url));
      for (const [id, known] of ids) if (known === tab) return id;
      const id = next++;
      ids.set(id, tab);
      return id;
    },
    page: (tab) => tabs.get(tab),
    navigate(tab, action) { if (typeof action === "object") tabs.set(tab, pageFor(action.url)); },
    close(tab) {
      tabs.delete(tab);
      logs.delete(tab);
      for (const [id, known] of [...ids]) if (known === tab) ids.delete(id);
    },
    onOpenTab: () => () => {},
    async snapshot(wcId) { await wait(); const { page } = tabOf(wcId); return { text: snapshotText(page), url: page.url, title: page.title }; },
    async click(wcId, ref) { await wait(); const { page } = tabOf(wcId); if (!Number.isInteger(ref) || ref < 1 || ref > page.lines.length) throw new Error("元素不在页面上"); return { ok: true }; },
    async type(wcId) { await wait(); tabOf(wcId); return { ok: true }; },
    async select(wcId, _ref, value) { await wait(); tabOf(wcId); return { ok: true, selected_value: value, selected_label: value }; },
    async press(wcId) { await wait(); tabOf(wcId); return { ok: true }; },
    async scroll(wcId, dy) { await wait(); tabOf(wcId); return { ok: true, scroll_y: Math.max(0, Math.round(dy)), max_scroll_y: 800, at_top: dy <= 0, at_bottom: false }; },
    async probe(wcId, cond) {
      await wait();
      const { page } = tabOf(wcId);
      const body = snapshotText(page);
      const matched = (!cond.url || page.url.includes(cond.url)) && (!cond.text || body.includes(cond.text)) && (!cond.textGone || !body.includes(cond.textGone));
      return { matched, url: page.url, title: page.title, readyState: "complete" };
    },
    async screenshot(wcId) { await wait(); tabOf(wcId); return { base64: SHOT, mime: "image/png" }; },
    async console(wcId) { await wait(); const { tab } = tabOf(wcId); return (logs.get(tab) ?? []).slice(); },
    async scopedFileUrl(_scope, path) { return `crossagents-file://mock/${encodeURIComponent(path.split(/[\\/]/).filter(Boolean).pop() || "index.html")}`; },
    async bookmarks() { return { source: null, entries: [{ kind: "url", id: "1", name: "Example Docs", url: "https://docs.example.com/" }] }; },
    async openExternal() { return { ok: true }; },
    async chromeStatus() { return { connected: false, port: 7422, extensionDir: "/tmp/chrome-extension", tabs: [] }; },
    async chromeAction() { return { ok: true }; },
    async chromeActivate() { return { ok: true }; },
    async openExtensionFolder() { return { dir: "/tmp/chrome-extension" }; },
  };
}
