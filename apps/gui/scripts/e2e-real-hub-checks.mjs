import assert from "node:assert/strict";

export function assertNoLegacyCopy(text, context) {
  for (const banned of ["中心", "远端执行节点", "满血", "这一轮", "收起分类", "展开分类", "主机与连接", "当前主机与设备"]) {
    assert.equal(text.includes(banned), false, `[${context}] Rendered DOM must not contain legacy copy '${banned}'`);
  }
}

export const SAMPLE_PYTHON_SOURCE = [
  "def demo_fold(items):",
  "    total = 0",
  "    for item in items:",
  "        total += item * 2",
  "    return total",
  "",
  "class Helper:",
  "    def compute(self, x):",
  "        value = demo_fold([x, x + 1])",
  "        return value + 1",
  "",
].join("\n");

/**
 * Verifies real-DOM v0.6.1 UX contracts on an active wide desktop session page:
 * - No layout-jumping `.composer-hint` row
 * - Distinct user bubble vs code block color tokens
 * - Real file tree -> sample.py -> floating non-blocking FileViewer -> VS Code code folding toggle
 */
export async function verifySessionUxAndFloatingViewer(page, waitUntil, consoleErrors) {
  const hintCount = await page.evaluate("document.querySelectorAll('.composer-hint').length");
  assert.equal(hintCount, 0, "Layout-jumping .composer-hint row must not exist under session composer");

  const tokens = await page.evaluate(`(() => {
    const cs = getComputedStyle(document.documentElement);
    return {
      bubble: cs.getPropertyValue('--color-user-bubble').trim(),
      code: cs.getPropertyValue('--color-code-bg').trim(),
    };
  })()`);
  assert.ok(tokens.bubble.length > 0 && tokens.code.length > 0, `Expected non-empty color tokens, got ${JSON.stringify(tokens)}`);
  assert.notEqual(
    tokens.bubble.toLowerCase(),
    tokens.code.toLowerCase(),
    `--color-user-bubble (${tokens.bubble}) and --color-code-bg (${tokens.code}) must be visually distinct`,
  );

  // Open the right tool column if closed, then switch to 文件 tab and open sample.py.
  await page.evaluate(`(() => {
    const btn = document.querySelector('button[aria-label="工具与浏览器"]');
    if (btn && btn.getAttribute('aria-pressed') !== 'true') btn.click();
  })()`);
  await waitUntil(
    page,
    '!!document.querySelector(".tool-column")',
    "Right tool column opened on session page",
    10_000,
    consoleErrors,
  );
  await page.evaluate(`(() => {
    const tab = [...document.querySelectorAll('.tool-head [role="tab"], .tool-head button')]
      .find((el) => (el.textContent || '').trim() === '文件');
    if (tab && tab.getAttribute('aria-selected') !== 'true') tab.click();
  })()`);
  await waitUntil(
    page,
    `[...document.querySelectorAll('.fv-node .name')].some((el) => el.textContent?.trim() === 'sample.py')`,
    "sample.py appeared in real FilesPane tree",
    10_000,
    consoleErrors,
  );
  await page.evaluate(`(() => {
    const node = [...document.querySelectorAll('.fv-node')].find(
      (el) => el.querySelector('.name')?.textContent?.trim() === 'sample.py',
    );
    if (!node) throw new Error('Missing sample.py node');
    node.click();
  })()`);
  await waitUntil(
    page,
    '!!document.querySelector(\'button[aria-label="放大"]\') && document.body.innerText.includes("def demo_fold")',
    "sample.py loaded in FilesPane preview",
    10_000,
    consoleErrors,
  );

  // Open floating FileViewer and verify backdrop is non-blocking (pointer-events: none) + code folding works.
  await page.evaluate(`document.querySelector('button[aria-label="放大"]').click()`);
  await waitUntil(
    page,
    '!!document.querySelector(\'[role="dialog"][aria-label="文件查看器"] button[aria-label="折叠第 1 行"]\')',
    "Floating FileViewer opened and loaded sample.py with line-1 fold chevron",
    10_000,
    consoleErrors,
  );
  const viewerState = await page.evaluate(`(() => {
    const dlg = document.querySelector('[role="dialog"][aria-label="文件查看器"]');
    const backdrop = dlg?.parentElement;
    return {
      backdropPointerEvents: backdrop ? getComputedStyle(backdrop).pointerEvents : null,
      dialogPointerEvents: dlg ? getComputedStyle(dlg).pointerEvents : null,
      hasFoldBtn: !!dlg?.querySelector('button[aria-label="折叠第 1 行"]'),
    };
  })()`);
  assert.equal(
    viewerState.backdropPointerEvents,
    "none",
    `Floating FileViewer backdrop must not block scrolling chat behind, got ${JSON.stringify(viewerState)}`,
  );
  assert.equal(viewerState.dialogPointerEvents, "auto");
  assert.equal(viewerState.hasFoldBtn, true, "Python function in sample.py must expose fold chevron on line 1");

  // Toggle fold on line 1 and confirm folded placeholder pill appears, then unfold and close.
  await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"] button[aria-label="折叠第 1 行"]').click()`);
  await waitUntil(
    page,
    '!!document.querySelector(\'[role="dialog"][aria-label="文件查看器"] button[aria-label="展开第 1 行"]\')',
    "Python function folded and shows expand toggle",
    10_000,
    consoleErrors,
  );
  const foldedText = await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"]').innerText`);
  assert.ok(/…\s*\d+\s*行/.test(foldedText), `Expected folded placeholder pill in viewer, got:\n${foldedText}`);
  await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"] button[aria-label="展开第 1 行"]').click()`);
  await waitUntil(
    page,
    '!!document.querySelector(\'[role="dialog"][aria-label="文件查看器"] button[aria-label="折叠第 1 行"]\')',
    "Python function unfolded back to expanded state",
    10_000,
    consoleErrors,
  );
  await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"] button[aria-label="关闭"]').click()`);
  await waitUntil(
    page,
    '!document.querySelector(\'[role="dialog"][aria-label="文件查看器"]\')',
    "Floating FileViewer closed cleanly",
    10_000,
    consoleErrors,
  );
}

/**
 * Verifies API version mismatch renders an explicit recovery UI instead of hanging on "加载中…".
 */
export async function verifyApiVersionMismatchRecovery(url, launchCdpBrowser, waitUntil, noSandbox) {
  const consoleErrors = [];
  const page = await launchCdpBrowser({
    width: 1024,
    height: 700,
    noSandbox,
    onConsoleError: (msg) => consoleErrors.push(msg),
  });
  try {
    await page.navigate(`${url}/#/`);
    await waitUntil(
      page,
      'document.body.innerText.includes("Hub 与客户端版本不匹配")',
      "API version mismatch screen displayed instead of hanging on 加载中…",
      15_000,
      consoleErrors,
    );
    const body = await page.evaluate("document.body.innerText");
    assert.ok(body.includes("v999"), `Expected mismatch UI to display server API version v999, got:\n${body}`);
    assert.equal(body.includes("加载中"), false, `Mismatch UI must not stay stuck on 加载中, got:\n${body}`);
    console.log("[PASS] Real-Hub Test 5 — API version mismatch renders recovery UI (never stuck on 加载中…)");
  } finally {
    await page.close();
  }
}
