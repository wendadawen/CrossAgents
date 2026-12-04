// Executes hub `browser.request` tool calls against built-in tabs or the Chrome companion bridge.

import { errorText } from "../../lib/apiClient";
import { getBrowserBridge, runBrowserWait } from "../../lib/browserControl";
import { OTHER_CONVERSATION, sameBrowserOwner, type BrowserOwner, type BrowserScope } from "../../lib/browserTabs";
import { browserScopeNow } from "../../state/paneStore";
import { isChromeTab, pageName } from "./model";
import {
  HUMAN_CONTROL,
  refOf,
  resolveRequestedUrl,
  tabInfoOf,
  type BrowserRequest,
} from "./requestModel";
import {
  navigatePage,
  stepAndWaitPage,
  whenAttached,
  whenLoaded,
} from "./navigation";
import { noteAgentRequest, type Page } from "./store";
import {
  closeBrowserPage,
  isPageLive,
  listOwnedPages,
  mustOwnedPage,
  openBrowserTab,
} from "./tabs";

type ToolResult = { ok: boolean; output?: unknown; error?: string };

async function runChromeTool(
  tool: string,
  input: Record<string, unknown>,
  fileUrl: (path: string) => Promise<string>,
  chromeAction: (payload: Record<string, unknown>) => Promise<unknown>,
  ensureScope: () => void,
): Promise<unknown> {
  if (tool === "browser_open") {
    const url = await resolveRequestedUrl(input, fileUrl);
    return chromeAction({ ...input, tool, url });
  }
  if (tool === "browser_wait") {
    return runBrowserWait({
      input,
      onTick: ensureScope,
      probe: (cond) =>
        chromeAction({
          tab: input.tab,
          tool: "browser_probe",
          ...(cond.text ? { text: cond.text } : {}),
          ...(cond.textGone ? { text_gone: cond.textGone } : {}),
          ...(cond.selector ? { selector: cond.selector } : {}),
          ...(cond.url ? { url: cond.url } : {}),
        }) as Promise<{ matched: boolean; url: string; title: string }>,
    });
  }
  return chromeAction({ ...input, tool });
}

async function runBrowserTool(
  tool: string,
  input: Record<string, unknown>,
  owner: BrowserOwner,
  control: (page: Page) => void,
): Promise<unknown> {
  const ensureScope = () => {
    if (owner.scope !== browserScopeNow()) throw new Error("Hub 已切换，浏览器操作已取消");
  };
  ensureScope();
  const browser = getBrowserBridge();
  if (!browser) throw new Error("这个窗口没有内置浏览器");

  if (tool === "browser_tabs") {
    const chromeStatus = await browser.chromeStatus?.().catch(() => null);
    ensureScope();
    const localTabs = listOwnedPages(owner).map(tabInfoOf);
    const extTabs = (chromeStatus?.tabs ?? []).map((t) => ({
      tab: t.tab,
      url: t.url,
      title: `${t.title} · Chrome`,
      controlled_by_human: false,
    }));
    return [...localTabs, ...extTabs];
  }

  const resolveAgentFileUrl = async (path: string) => {
    if (!browser.scopedFileUrl || !owner.agentId) {
      throw new Error("当前连接不支持预览工作区文件");
    }
    ensureScope();
    return browser.scopedFileUrl(`/v1/agents/${encodeURIComponent(owner.agentId)}`, path);
  };

  if (isChromeTab(input.tab) && browser.chromeAction) {
    return runChromeTool(tool, input, resolveAgentFileUrl, (payload) => {
      ensureScope();
      return browser.chromeAction!(payload);
    }, ensureScope);
  }

  if (tool === "browser_open") {
    const known = typeof input.tab === "string" && input.tab
      ? mustOwnedPage(input.tab, "browser_open", owner) : undefined;
    if (known) control(known);
    const url = await resolveRequestedUrl(input, resolveAgentFileUrl);
    ensureScope();
    if (known) {
      control(known);
      navigatePage(known, url);
      await whenLoaded(known);
      return { tab: known.id, url: known.url, title: pageName(known) };
    }
    const page = openBrowserTab({ url, owner });
    control(page);
    await whenLoaded(page);
    return { tab: page.id, url: page.url, title: pageName(page) };
  }

  const page = mustOwnedPage(input.tab, tool, owner);
  control(page);
  if (tool === "browser_close") {
    await closeBrowserPage(page);
    return { ok: true };
  }
  if (tool === "browser_navigate") {
    const action = input.action;
    if (action !== "back" && action !== "forward" && action !== "reload") {
      throw new Error("browser_navigate 的 action 是 back、forward 或 reload");
    }
    await stepAndWaitPage(page, action);
    return { ok: true, action };
  }

  const wcId = await whenAttached(page);
  control(page);
  switch (tool) {
    case "browser_snapshot": {
      const selector = typeof input.selector === "string" && input.selector.trim() ? input.selector.trim() : undefined;
      const maxChars =
        input.max_chars !== undefined && Number.isFinite(Number(input.max_chars))
          ? Math.round(Number(input.max_chars))
          : undefined;
      return browser.snapshot(wcId, { selector, maxChars });
    }
    case "browser_click":
      await browser.click(wcId, refOf(input.ref));
      return { ok: true };
    case "browser_type": {
      const text = typeof input.text === "string" ? input.text : String(input.text ?? "");
      await browser.type(wcId, refOf(input.ref), text, input.submit === true, input.clear !== false);
      return { ok: true };
    }
    case "browser_select":
      if (typeof input.value !== "string" || !input.value) throw new Error("browser_select 要给非空 value");
      return browser.select(wcId, refOf(input.ref), input.value);
    case "browser_press":
      if (typeof input.key !== "string" || !input.key) throw new Error("browser_press 要给 key");
      await browser.press(wcId, input.key);
      return { ok: true };
    case "browser_scroll": {
      const dy = Number(input.dy);
      if (!Number.isFinite(dy)) throw new Error("browser_scroll 的 dy 要是数字");
      const ref = input.ref !== undefined && input.ref !== null ? refOf(input.ref) : undefined;
      return browser.scroll(wcId, dy, ref);
    }
    case "browser_wait":
      return runBrowserWait({
        input,
        onTick: () => {
          if (!isPageLive(page)) throw new Error("浏览器标签已关闭");
          if (page.controller?.kind === "human") throw new Error(HUMAN_CONTROL);
          control(page);
        },
        probe: async (cond) => {
          const id = await whenAttached(page);
          control(page);
          return browser.probe(id, cond);
        },
      });
    case "browser_screenshot": {
      const shot = await browser.screenshot(wcId);
      return { image_base64: shot.base64, mime: shot.mime };
    }
    case "browser_console":
      return browser.console(wcId);
    default:
      throw new Error(`不认识的浏览器工具：${tool}`);
  }
}

/** Claims a hub `browser.request` and posts its result; skips if another window claimed it first. */
export async function serveBrowserRequest(
  request: BrowserRequest,
  scope: BrowserScope,
  hub: {
    claim(id: string): Promise<unknown>;
    postResult(id: string, result: ToolResult): Promise<void>;
  },
) {
  const current = () => scope === browserScopeNow();
  if (!current()) return;
  try {
    await hub.claim(request.id);
  } catch {
    return;
  }
  if (!current()) return;

  const owner = { scope, agentId: request.agentId };
  const take = (page: Page) => {
    if (!isPageLive(page)) throw new Error("浏览器标签已关闭");
    if (!sameBrowserOwner(page.owner, owner)) throw new Error(OTHER_CONVERSATION);
    if (page.controller?.kind === "human") throw new Error(HUMAN_CONTROL);
    noteAgentRequest(page, request.agent);
  };
  let result: ToolResult;
  try {
    result = { ok: true, output: await runBrowserTool(request.tool, request.input, owner, take) };
  } catch (err) {
    result = { ok: false, error: errorText(err) };
  }
  if (current()) await hub.postResult(request.id, result).catch(() => undefined);
}
