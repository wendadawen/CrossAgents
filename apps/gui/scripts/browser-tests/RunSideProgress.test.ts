import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

test("Chromium keeps progress segments in one bounded row at desktop and phone widths", { timeout: 60_000 }, async () => {
  // Use the same real browser runner as the GUI's other Chromium CI tests.
  const browserModule = new URL("../cdp-browser.mjs", import.meta.url).href;
  const { launchCdpBrowser } = (await import(browserModule)) as {
    launchCdpBrowser(options: { width: number; height: number }): Promise<{
      navigate(url: string): Promise<void>;
      evaluate(expression: string): Promise<unknown>;
      close(): Promise<void>;
    }>;
  };
  type Layout = { mode: string; count: number; width: number; trackWidth: number; oneRow: boolean; contained: boolean; visible: boolean };
  const css = readFileSync(new URL("../../src/features/session/WorkSide.module.css", import.meta.url), "utf8");
  const page = await launchCdpBrowser({ width: 1024, height: 768 });
  try {
    const html = `<style>
      :root { --space-0-5: 2px; --space-1: 4px; --sp-2: 8px; --fs-ui: 12px; --radius-full: 999px; }
      ${css}
    </style><main style="container: app / inline-size; width: 390px"></main>`;
    await page.navigate(`data:text/html;charset=utf-8,${encodeURIComponent(html)}`);
    const layouts = (await page.evaluate(`(() => {
      const root = document.querySelector('main');
      const results = [];
      for (const [mode, width, viewport] of [['side', 220, 390], ['side', 520, 900], ['header', 120, 390], ['header', 180, 900]]) {
        root.style.width = viewport + 'px';
        for (const count of [1, 17, 250, 1000]) {
          const shell = document.createElement(mode === 'header' ? 'button' : 'div');
          if (mode === 'header') shell.className = 'workStrip workStripInline';
          shell.style.width = width + 'px';
          const track = document.createElement('span');
          track.className = 'progressSegments';
          shell.appendChild(track);
          for (let i = 0; i < count; i++) {
            const segment = document.createElement(mode === 'header' ? 'span' : 'a');
            if (mode === 'side') segment.href = '#task-' + i;
            segment.className = 'progressSegment toneOk';
            track.appendChild(segment);
          }
          if (mode === 'header') {
            const label = document.createElement('span');
            label.className = 'progressCount';
            label.textContent = '12/17 完成';
            shell.appendChild(label);
            const waiting = document.createElement('span');
            waiting.className = 'workStripYou';
            shell.appendChild(waiting);
            const chevron = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
            chevron.setAttribute('width', '12');
            chevron.setAttribute('height', '12');
            shell.appendChild(chevron);
          }
          root.appendChild(shell);
          const bounds = track.getBoundingClientRect();
          const segments = Array.from(track.children, segment => segment.getBoundingClientRect());
          results.push({
            mode, count, width, trackWidth: bounds.width,
            oneRow: segments.every(segment => Math.abs(segment.top - bounds.top) < 1 && segment.height <= 5.1),
            contained: track.scrollWidth <= track.clientWidth + 1 && segments.every(segment => segment.left >= bounds.left - 1 && segment.right <= bounds.right + 1),
            visible: count > 17 || segments.every(segment => segment.width > 0),
          });
          shell.remove();
        }
      }
      return results;
    })()`)) as Layout[];
    assert.equal(layouts.length, 16);
    for (const layout of layouts) {
      assert.ok(layout.trackWidth > 0 && layout.oneRow && layout.contained && layout.visible, JSON.stringify(layout));
    }
  } finally {
    await page.close();
  }
});
