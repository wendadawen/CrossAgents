// Executes hub `browser.request` tool calls against built-in tabs or the Chrome companion bridge.

import { errorText } from "../../lib/apiClient";
import { getBrowserBridge, runBrowserWait } from "../../lib/browserControl";
import { ownedBy, refusal } from "../../lib/browserTabs";
import { showDockOf } from "../../state/paneTabs";
import { viewerNow } from "../../state/paneStore";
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
  closeBrowserTab,
  getPage,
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
): Promise<unknown> {
  if (tool === "browser_open") {
    const url = await resolveRequestedUrl(input, fileUrl);
    return chromeAction({ ...input, tool, url });
  }
  if (tool === "browser_wait") {
    return runBrowserWait({
      input,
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

export async function runBrowserTool(
  tool: string,
  input: Record<string, unknown>,
  agentId: string,
  control: (page: Page) => void,
): Promise<unknown> {
  const browser = getBrowserBridge();
  if (!browser) throw new Error("这个窗口没有内置浏览器");

  if (tool === "browser_tabs") {
    const localTabs = listOwnedPages(agentId).map(tabInfoOf);
    const chromeStatus = await browser.chromeStatus?.().catch(() => null);
    const extTabs = (chromeStatus?.tabs ?? []).map((t) => ({
      tab: t.tab,
      url: t.url,
      title: `${t.title} · Chrome`,
      controlled_by_human: false,
    }));
    return [...localTabs, ...extTabs];
  }

  const resolveAgentFileUrl = async (path: string) => {
    if (!browser.scopedFileUrl || !agentId) {
      throw new Error("当前连接不支持预览工作区文件");
    }
    return browser.scopedFileUrl(`/v1/agents/${encodeURIComponent(agentId)}`, path);
  };

  if (isChromeTab(input.tab) && browser.chromeAction) {
    return runChromeTool(tool, input, resolveAgentFileUrl, browser.chromeAction);
  }

  if (tool === "browser_open") {
    const url = await resolveRequestedUrl(input, resolveAgentFileUrl);
    if (typeof input.tab === "string" && input.tab) {
      const known = mustOwnedPage(input.tab, "browser_open", agentId);
      navigatePage(known, url);
      await whenLoaded(known);
      return { tab: known.id, url: known.url, title: pageName(known) };
    }
    const page = openBrowserTab({ url, owner: agentId });
    control(page);
    if (ownedBy(agentId, viewerNow())) showDockOf(page.tab);
    await whenLoaded(page);
    return { tab: page.id, url: page.url, title: pageName(page) };
  }

  const page = mustOwnedPage(input.tab, tool, agentId);
  if (tool === "browser_close") {
    closeBrowserTab(page.tab);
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
        probe: async (cond) => browser.probe(await whenAttached(page), cond),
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
  hub: {
    claim(id: string): Promise<unknown>;
    postResult(id: string, result: ToolResult): Promise<void>;
  },
) {
  try {
    await hub.claim(request.id);
  } catch {
    return;
  }
  const target = getPage(request.input.tab);
  const no = target && refusal(target.owner, request.agentId);
  if (no) {
    await hub.postResult(request.id, { ok: false, error: no }).catch(() => undefined);
    return;
  }
  if (target?.controller?.kind === "human") {
    await hub.postResult(request.id, { ok: false, error: HUMAN_CONTROL }).catch(() => undefined);
    return;
  }
  const take = (page: Page) => noteAgentRequest(page, request.agent);
  if (target) take(target);
  let result: ToolResult;
  try {
    result = { ok: true, output: await runBrowserTool(request.tool, request.input, request.agentId, take) };
  } catch (err) {
    result = { ok: false, error: errorText(err) };
  }
  await hub.postResult(request.id, result).catch(() => undefined);
}
