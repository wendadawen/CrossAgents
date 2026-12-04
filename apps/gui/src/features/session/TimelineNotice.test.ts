import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { groupTimelineNotices, type NoticeEntry } from "./TimelineNoticeModel.ts";

const source = (name: string) => readFileSync(new URL(name, import.meta.url), "utf8");
const conflict = "conflict: 防国内 IP 直连保护已拦截：当前检测到 vm2api 的真实出口 IP 为 2408:840d:d50:c9d:4165:ad12:9b9b:84c3（中国大陆），为防止账号风险已阻止启动 codex。请前往「设置 → 代理」配置海外代理，或关闭 codex 的防国内 IP 保护。";
const longMessage = `https://example.invalid/${"x".repeat(220)}\ncommand --argument=${"Y".repeat(300)}`;
const dockMessage = `cannot restore ${"Z".repeat(300)}`;

test("the dock does not repeat a historical failure or constrain errors to a nowrap line", () => {
  assert.doesNotMatch(source("./SessionDock.tsx"), /transcriptError|transcriptExit|errorBarMono/);
  assert.doesNotMatch(source("./SessionPage.tsx"), /transcriptError|transcriptExit/);
  assert.match(source("./ConversationStream.tsx"), /groupTimelineNotices\(byTime\(visible, shownNotes\)\)/);
  assert.match(source("./TurnItem.tsx"), /<SessionError message=\{item.message\}/);
  assert.doesNotMatch(source("./Session.module.css"), /\.timelineNotice\b|\.errorBarMono\b/);
});

test("only adjacent errors of the same cause share a card, preserving all event identities and diagnostics", () => {
  const notice = (seq: number, message: string, level: NoticeEntry["level"] = "error"): NoticeEntry => ({
    kind: "notice", id: `notice-${seq}`, seq, at: `2026-12-04T11:0${seq}:00Z`, level, message,
  });
  const first = notice(1, conflict);
  const second = notice(2, conflict.replace("vm2api", "other"));
  const warning = notice(3, "warning", "warning");
  const later = notice(4, conflict);
  const unknown = notice(5, longMessage);
  const different = notice(6, longMessage + "!");
  const groups = groupTimelineNotices([first, second, warning, later, unknown, different]);
  assert.deepEqual(groups, [{item: first, attempts: [first, second]}, {item: warning}, {item: later}, {item: unknown}, {item: different}]);
});

test("real notice content remains accessible and contained on phone and desktop", { skip: !process.env.CI, timeout: 120_000 }, async () => {
  const { createServer } = await import("vite");
  const browserModule = new URL("../../../scripts/cdp-browser.mjs", import.meta.url).href;
  const { launchCdpBrowser } = (await import(browserModule)) as {
    launchCdpBrowser(options: { width: number; height: number; mobile: boolean }): Promise<{
      navigate(url: string): Promise<void>;
      evaluate(expression: string): Promise<unknown>;
      send(method: string, params: object): Promise<unknown>;
      close(): Promise<void>;
    }>;
  };
  const root = fileURLToPath(new URL("../../../", import.meta.url));
  const entry = "virtual:timeline-notice-test";
  const server = await createServer({
    root,
    configFile: false,
    optimizeDeps: { noDiscovery: true, include: ["react", "react-dom/client", "react/jsx-runtime", "react/jsx-dev-runtime", "lucide-react"] },
    server: { host: "127.0.0.1", port: 0, hmr: false },
    plugins: [{
      name: "timeline-notice-fixture",
      resolveId(id) { return id === entry ? `\0${id}` : undefined; },
      load(id) {
        if (id !== `\0${entry}`) return;
        return `import React from 'react';
          import { createRoot } from 'react-dom/client';
          import { TimelineNoticeRow, SessionError } from '/src/features/session/TimelineNotice.tsx';
          import { groupTimelineNotices } from '/src/features/session/TimelineNoticeModel.ts';
          import sl from '/src/features/session/StreamLayout.module.css';
          import '/src/styles/tokens.css';
          import '/src/styles/base.css';
          import '/src/styles/session.css';
          const h = React.createElement;
          const notice = (id, message) => ({kind:'notice', id, seq: Number(id), level:'error', message, at:'2026-12-04T11:0' + id + ':00Z'});
          const entries = [notice('1', ${JSON.stringify(conflict)}), notice('2', ${JSON.stringify(conflict.replace("vm2api", "other"))}), notice('3', ${JSON.stringify(longMessage)}), notice('4', '连接失败')];
          createRoot(document.getElementById('root')).render(h('section', {className:'pane'},
            h('div', {className: sl.convo}, h('div', {className: sl.convoInner},
              groupTimelineNotices(entries).map(({item, attempts}) => h(TimelineNoticeRow, {key: item.id, notice: item, attempts})))),
            h('div', {className:'dock'}, h(SessionError, {message:${JSON.stringify(dockMessage)}, dock:true}))));`;
      },
      configureServer(vite) {
        vite.middlewares.use("/fixture", (_req, res) => {
          res.setHeader("Content-Type", "text/html; charset=utf-8");
          res.end(`<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1"><style>#root{display:flex;container:app/inline-size}</style><div id="root"></div><script type="module" src="/@id/__x00__${entry}"></script>`);
        });
      },
    }],
  });
  try {
    await server.listen();
    const address = server.httpServer?.address();
    assert.ok(address && typeof address !== "string");
    const bounded = `[document.documentElement, document.querySelector('.pane'), document.querySelector('.dock'), ...document.querySelectorAll('[data-timeline-notice], [data-error-detail]')]
      .every(element => element.scrollWidth <= element.clientWidth + 1 && element.getBoundingClientRect().right <= innerWidth + 1)`;
    for (const width of [320, 390, 1024]) {
      const mobile = width < 500;
      const page = await launchCdpBrowser({ width, height: 800, mobile });
      try {
        const origin = `http://127.0.0.1:${address.port}`;
        await page.send("Browser.grantPermissions", { origin, permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"] });
        await page.navigate(`${origin}/fixture`);
        await page.send("Page.bringToFront", {});
        const result = await page.evaluate(`(async () => {
          const deadline = Date.now() + 15000;
          while (document.querySelectorAll('[data-timeline-notice]').length < 3) {
            if (Date.now() > deadline) throw Error('notice fixture failed to render');
            await new Promise(resolve => setTimeout(resolve, 50));
          }
          const rows = [...document.querySelectorAll('[data-timeline-notice]')];
          const dock = document.querySelector('.dock');
          const rowText = rows.map(row => row.innerText);
          const dockBefore = dock.innerText;
          const count = rows.length;
          const collapsed = ${bounded};
          for (const summary of document.querySelectorAll('details > summary')) summary.click();
          const detail = rows.map(row => [...row.querySelectorAll('[data-error-detail]')].map(node => node.textContent));
          return { count, rowText, detail, collapsed, dockBefore, dockDetail: dock.querySelector('[data-error-detail]')?.textContent };
        })()`) as { count: number; rowText: string[]; detail: string[][]; collapsed: boolean; dockBefore: string; dockDetail: string };
        assert.equal(result.count, 3);
        assert.match(result.rowText[0], /防国内 IP 直连保护已拦截/);
        assert.doesNotMatch(result.rowText[0], /vm2api|2408:|关闭/);
        assert.match(result.rowText[0], /详情/);
        assert.match(result.rowText[0], /2 次/);
        assert.doesNotMatch(result.rowText[1], /https:\/\/|YYYYYYYY/);
        assert.equal(result.rowText[2].match(/连接失败/g)?.length, 1);
        assert.deepEqual(result.detail[0], [conflict, conflict.replace("vm2api", "other")]);
        assert.deepEqual(result.detail[1], [longMessage]);
        assert.deepEqual(result.detail[2], []);
        assert.doesNotMatch(result.dockBefore, /ZZZZZZ/);
        assert.equal(result.dockDetail, dockMessage);

        // Clipboard access is gated by focus and browser user activation. A DOM click
        // only calls the handler and does not exercise the input path used by people.
        const copySelector = '[data-timeline-notice="1"] button';
        const { x, y } = await page.evaluate(`(() => {
          if (!isSecureContext || !document.hasFocus() || !navigator.clipboard) throw Error('clipboard fixture is not ready');
          const copy = document.querySelector(${JSON.stringify(copySelector)});
          if (!copy) throw Error('copy control missing');
          copy.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
          const rect = copy.getBoundingClientRect();
          const x = rect.left + rect.width / 2;
          const y = rect.top + rect.height / 2;
          if (!copy.contains(document.elementFromPoint(x, y))) throw Error('copy control is not hittable');
          copy.addEventListener('click', event => {
            copy.dataset.copyActivation = String(event.isTrusted && navigator.userActivation.isActive && document.hasFocus());
          }, { once: true });
          return { x, y };
        })()`) as { x: number; y: number };
        if (mobile) {
          await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
          await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
        } else {
          await page.send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", clickCount: 1 });
          await page.send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", clickCount: 1 });
        }
        const { copied, expanded } = await page.evaluate(`(async () => {
          const copy = document.querySelector(${JSON.stringify(copySelector)});
          const status = copy.querySelector('[role="status"][aria-live="polite"]');
          if (!status) throw Error('accessible copy status missing');
          const deadline = Date.now() + 15000;
          while (status.textContent !== '已复制' || !copy.innerText.includes('已复制')) {
            if (status.textContent === '复制失败' || Date.now() > deadline) {
              throw Error('copy failed: ' + status.textContent + ', active trusted click: ' + copy.dataset.copyActivation);
            }
            await new Promise(resolve => setTimeout(resolve, 50));
          }
          if (copy.dataset.copyActivation !== 'true') throw Error('copy did not receive an active trusted click');
          const copied = await navigator.clipboard.readText();
          return { copied, expanded: ${bounded} };
        })()`) as { copied: string; expanded: boolean };
        assert.ok(result.collapsed && expanded, `overflow at ${width}px`);
        assert.equal(copied, conflict, `clipboard content at ${width}px`);
      } finally {
        await page.close();
      }
    }
  } finally {
    await server.close();
  }
});
