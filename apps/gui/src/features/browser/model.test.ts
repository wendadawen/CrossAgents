import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { createNativeWebview, observeWebviewOcclusion } from "./nativeWebview.ts";
import {
  canGoBack,
  canGoForward,
  createHistory,
  pushHistory,
  stepHistory,
} from "./historyModel.ts";
import {
  addressBarValue,
  browserUrl,
  formatFailLoadError,
  hostLabel,
  isChromeTab,
  isExternalHttpUrl,
  isHtmlPath,
  pageName,
  tabIdFromValue,
} from "./model.ts";
import {
  parseBrowserRequest,
  refOf,
  resolveRequestedUrl,
  tabInfoOf,
} from "./requestModel.ts";

test("browserUrl normalizes typed URLs and preserves allowed schemes", () => {
  assert.equal(browserUrl("   "), null);
  assert.equal(browserUrl("example.com/docs"), "https://example.com/docs");
  assert.equal(browserUrl("http://localhost:3000"), "http://localhost:3000");
  assert.equal(browserUrl("about:blank"), "about:blank");
  assert.equal(browserUrl("crossagents-file://mock/index.html"), "crossagents-file://mock/index.html");
  assert.equal(addressBarValue("about:blank"), "");
  assert.equal(addressBarValue("https://example.com"), "https://example.com");
});

test("pageName and hostLabel format titles, preview filenames, and fallbacks", () => {
  assert.equal(pageName({ title: "  Docs  ", url: "https://example.com" }), "Docs");
  assert.equal(pageName({ title: "", url: "about:blank" }), "新标签页");
  assert.equal(pageName({ title: "", url: "" }), "新标签页");
  assert.equal(pageName({ title: "", url: "crossagents-file://mock/my%20page.html" }), "my page.html");
  assert.equal(pageName({ title: "", url: "http://crossagents-preview.localhost/app/demo.html" }), "demo.html");
  assert.equal(pageName({ title: "", url: "https://sub.example.com/a/b" }), "sub.example.com");
  assert.equal(hostLabel("https://sub.example.com/a/b"), "sub.example.com");
  assert.equal(hostLabel("not-a-url"), "not-a-url");
});

test("tab and URL predicates detect html files, external http URLs, chrome tabs, and refs", () => {
  assert.equal(isHtmlPath("dist/index.html "), true);
  assert.equal(isHtmlPath("page.HTM"), true);
  assert.equal(isHtmlPath("app.tsx"), false);

  assert.equal(isExternalHttpUrl("https://example.com"), true);
  assert.equal(isExternalHttpUrl("http://127.0.0.1:8080"), true);
  assert.equal(isExternalHttpUrl("crossagents-file://mock/a.html"), false);

  assert.equal(isChromeTab("chrome"), true);
  assert.equal(isChromeTab("chrome:new"), true);
  assert.equal(isChromeTab("chrome:42"), true);
  assert.equal(isChromeTab("web:abc"), false);
  assert.equal(isChromeTab(null), false);

  assert.equal(tabIdFromValue("web:abc123"), "abc123");
  assert.equal(tabIdFromValue("abc123"), "abc123");
  assert.equal(tabIdFromValue(""), null);

  assert.equal(refOf("3"), 3);
  assert.throws(() => refOf(0), /正整数/);
  assert.throws(() => refOf("abc"), /正整数/);
});

test("parseBrowserRequest validates hub browser.request payloads", () => {
  assert.equal(parseBrowserRequest(null), null);
  assert.equal(parseBrowserRequest({ type: "other", data: { id: "1", tool: "t" } }), null);
  assert.equal(parseBrowserRequest({ type: "browser.request", data: { id: 1, tool: "t" } }), null);
  assert.equal(parseBrowserRequest({ type: "browser.request", data: { id: "1", tool: "t", agent: { name: "Maya" } } }), null);

  assert.deepEqual(
    parseBrowserRequest({
      type: "browser.request",
      data: { id: "req-1", tool: "browser_click", input: { tab: "t1", ref: 2 }, agent: { id: "a1", name: "Rex" } },
    }),
    {
      id: "req-1",
      tool: "browser_click",
      input: { tab: "t1", ref: 2 },
      agent: "Rex",
      agentId: "a1",
    },
  );
});

test("resolveRequestedUrl handles url, path, normalization, and missing input", async () => {
  assert.equal(await resolveRequestedUrl({ url: "example.com" }, async () => ""), "https://example.com");
  assert.equal(
    await resolveRequestedUrl({ path: "/tmp/a.html" }, async (p) => `crossagents-file://local${p}`),
    "crossagents-file://local/tmp/a.html",
  );
  await assert.rejects(() => resolveRequestedUrl({}, async () => ""), /url 或 path/);
});

test("navigation history tracks push, back, forward, and branching", () => {
  let h = createHistory();
  assert.equal(canGoBack(h), false);
  assert.equal(canGoForward(h), false);

  h = pushHistory(h, "https://a.example");
  h = pushHistory(h, "https://a.example");
  assert.equal(h.entries.length, 1);

  h = pushHistory(h, "https://b.example");
  assert.equal(canGoBack(h), true);
  assert.equal(canGoForward(h), false);

  const back = stepHistory(h, "back");
  assert.equal(back.direction, -1);
  assert.equal(canGoBack(back.next), false);
  assert.equal(canGoForward(back.next), true);

  const branched = pushHistory(back.next, "https://c.example");
  assert.deepEqual(branched.entries, ["https://a.example", "https://c.example"]);
  assert.equal(branched.index, 1);

  const fwd = stepHistory(back.next, "forward");
  assert.equal(fwd.direction, 1);
  assert.equal(fwd.next.index, 1);
});

test("tabInfoOf and formatFailLoadError summarize tab control and errors", () => {
  assert.deepEqual(
    tabInfoOf({ id: "t1", url: "https://example.com", title: "", controller: { kind: "human" } }),
    { tab: "t1", url: "https://example.com", title: "example.com", controlled_by_human: true },
  );
  assert.equal(formatFailLoadError("ERR_CONNECTION_REFUSED", -102), "打不开这个页面：ERR_CONNECTION_REFUSED（-102）");
  assert.equal(formatFailLoadError(undefined, undefined), "打不开这个页面：加载失败");
});

test("observeWebviewOcclusion never attaches subtree:true to document.body and BrowserToolbar syncs draft only on url change", () => {
  const observed: Array<{ target: unknown; opts: MutationObserverInit }> = [];
  const hostParent = { id: "host-parent" } as unknown as Node;
  const host = { id: "host", parentElement: hostParent } as unknown as Node & { parentElement: Node };
  const body = { id: "body" } as unknown as Node;
  const root = { id: "root" } as unknown as Node;

  observeWebviewOcclusion(
    host,
    { observe: (target, opts) => observed.push({ target, opts: opts ?? {} }) },
    { body, getElementById: (id) => (id === "root" ? root : null) },
  );

  const bodyCall = observed.find((o) => o.target === body);
  assert.ok(bodyCall, "document.body top-level portal root should be observed");
  assert.equal(bodyCall.opts.subtree, false, "document.body must NOT use subtree: true");
  assert.equal(observed.some((o) => o.target === host), true);
  assert.equal(observed.some((o) => o.target === hostParent), true);
  assert.equal(observed.some((o) => o.target === root && o.opts.subtree === false), true);

  const toolbarSrc = readFileSync(new URL("./BrowserToolbar.tsx", import.meta.url), "utf8");
  assert.equal(toolbarSrc.includes("}, [url]);"), true);
  assert.equal(toolbarSrc.includes("}, [url, typing]);"), false);
});

test("native popup stays on its opener channel and disposed callbacks are ignored", async () => {
  const callbacks = new Map<string, (event: import("../../browserBridge.d.ts").NativeBrowserEvent) => void>();
  const closed: string[] = [];
  const navigated: string[] = [];
  let finishCreate!: () => void;
  const pending = new Promise<void>((resolve) => { finishCreate = resolve; });
  const native: import("../../browserBridge.d.ts").NativeBrowser = {
    create: (id, _hostId, _url, event) => {
      callbacks.set(id, event);
      return id === "first" ? pending : Promise.resolve();
    },
    bounds: async () => {},
    navigate: async (id) => { navigated.push(id); },
    step: async () => {},
    style: async () => {},
    close: async (id) => { closed.push(id); },
  };
  const opens: string[] = [];
  const eventsFor = (name: string) => ({
    onOpen: (url: string) => { opens.push(`${name}:${url}`); },
    onStarted: () => {},
    onFinished: () => {},
    onTitle: () => {},
    onError: () => {},
  });
  const a = createNativeWebview(native, "first", "hub-a", "about:blank", eventsFor("A"));
  const b = createNativeWebview(native, "second", "hub-a", "about:blank", eventsFor("B"));
  callbacks.get("first")!({ kind: "open", url: "https://a.example/" });
  callbacks.get("second")!({ kind: "open", url: "https://b.example/" });
  const lateNavigate = a.navigate("https://late.example/");
  const closing = a.dispose();
  callbacks.get("first")!({ kind: "open", url: "https://closed.example/" });
  finishCreate();
  await assert.rejects(lateNavigate, /已关闭/);
  await closing;
  assert.deepEqual(closed, ["first"]);
  assert.deepEqual(navigated, []);
  assert.deepEqual(opens, ["A:https://a.example/", "B:https://b.example/"]);
  await b.dispose();
});
