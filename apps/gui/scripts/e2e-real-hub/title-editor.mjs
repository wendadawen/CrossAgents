import assert from "node:assert/strict";
import { waitUntil } from "./harness.mjs";

const head = ".ca-chat-head";
const titles = `${head} .ca-chat-titles`;
const titleInput = `${titles} input`;
const titleButton = `${titles} > button`;
const moreButton = `${head} button[aria-label="更多操作"]`;
const progressButton = `${titles} button[aria-expanded]`;

async function headerLayout(page, selector) {
  return page.evaluate(`(() => {
    const head = document.querySelector(${JSON.stringify(head)});
    const titles = document.querySelector(${JSON.stringify(titles)});
    const title = document.querySelector(${JSON.stringify(selector)});
    const box = el => {
      if (!el) return null;
      const {left, top, right, bottom, width, height} = el.getBoundingClientRect();
      return {left, top, right, bottom, width, height};
    };
    const progress = document.querySelector(${JSON.stringify(progressButton)});
    const status = head.querySelector('[role="status"]');
    const more = document.querySelector(${JSON.stringify(moreButton)});
    const hittable = el => {
      if (!el) return false;
      const r = box(el);
      return el.contains(document.elementFromPoint(r.left + r.width/2, r.top + r.height/2));
    };
    return {head: box(head), titles: box(titles), title: box(title), progress: box(progress), status: box(status), more: box(more),
      progressHittable: progress ? hittable(progress) : true, moreHittable: hittable(more),
      overflow: document.documentElement.scrollWidth > innerWidth || head.scrollWidth > head.clientWidth + 1};
  })()`);
}

function assertHeaderLayout(before, editing, label) {
  const close = (a, b) => Math.abs(a - b) <= 2;
  const contains = (outer, inner) => inner.width > 0 && inner.height > 0 && inner.left >= outer.left - 1 && inner.right <= outer.right + 1 && inner.top >= outer.top - 1 && inner.bottom <= outer.bottom + 1;
  const details = `${label}: ${JSON.stringify({before, editing})}`;
  assert.equal(editing.overflow, false, details);
  assert.ok(close(before.head.height, editing.head.height) && close(before.head.top, editing.head.top), details);
  assert.ok(contains(editing.titles, editing.title) && contains(editing.head, editing.title), details);
  assert.ok(close(before.title.height, editing.title.height), details);
  assert.ok(editing.moreHittable && editing.progressHittable, details);
  for (const key of ["progress", "status", "more"]) {
    if (!before[key]) continue;
    assert.ok(editing[key] && contains(editing.head, editing[key]), details);
    assert.ok(close(before[key].top, editing[key].top) && close(before[key].left, editing[key].left), details);
  }
  if (editing.progress) assert.ok(editing.title.bottom <= editing.progress.top + 1 && contains(editing.titles, editing.progress), details);
}

const click = (page, selector) => page.evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`);
async function press(page, selector, narrow) {
  const { x, y } = await page.evaluate(`(() => {
    const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
    return {x: r.left + r.width/2, y: r.top + r.height/2};
  })()`);
  if (narrow) {
    await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  } else {
    await page.send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", clickCount: 1 });
    await page.send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", clickCount: 1 });
  }
}
const draft = (page, selector, value) => page.evaluate(`(() => {
  const input = document.querySelector(${JSON.stringify(selector)});
  input.focus();
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, ${JSON.stringify(value)});
  input.dispatchEvent(new Event('input', {bubbles: true}));
})()`);
const finish = (page, selector, key, composing = false) => page.evaluate(`(() => {
  const input = document.querySelector(${JSON.stringify(selector)});
  input.dispatchEvent(new KeyboardEvent('keydown', {key: ${JSON.stringify(key)}, bubbles: true, cancelable: true, isComposing: ${composing}}));
  if (!${composing}) input.blur();
})()`);

/** Exercise the production React controls, real computed layout and real Hub mutations. */
export async function verifyTitleEditor(page, fixture, solo, narrow, consoleErrors = []) {
  const mode = narrow ? "narrow" : "wide";
  const ready = (expr, label) => waitUntil(page, expr, `${mode} ${label}`, 10_000, consoleErrors);
  const open = async (hash, selector) => {
    await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
    await ready(`!!document.querySelector(${JSON.stringify(selector)})`, `open ${hash}`);
    await ready(`!document.querySelector('.frame-main')?.getAnimations().some(a => a.playState === 'running')`, "page navigation settled");
  };
  // Observe the actual calls without changing the network, responses, or request timing.
  await page.evaluate(`(() => {
    const fetch = window.fetch;
    const writes = [];
    window.__titleEditorCalls = {fetch, writes};
    window.fetch = (...args) => {
      if (args[1]?.method === 'POST') writes.push(String(args[0]));
      return fetch.apply(window, args);
    };
  })()`);
  const writesTo = (path) => page.evaluate(`window.__titleEditorCalls.writes.filter(path => path === ${JSON.stringify(path)}).length`);
  const startEdit = async (button, input) => {
    await click(page, button);
    await ready(`!!document.querySelector(${JSON.stringify(input)})`, "editor mounted");
    if (narrow) assert.equal(await page.evaluate(`document.activeElement === document.querySelector(${JSON.stringify(input)})`), false, "Touch rename must not force the keyboard up");
  };
  try {
    const workPath = `/v1/works/${fixture.work}/title`;
    await open(`#/work/${fixture.work}/${fixture.second.id}`, `${titles} button[title="点击改名"]`);
    if (narrow) await ready(`!!document.querySelector(${JSON.stringify(progressButton)})`, "inline round progress present");
    const original = await page.evaluate(`document.querySelector(${JSON.stringify(titleButton)}).textContent`);
    const long = `${mode} ${"团队重命名长标题".repeat(25)}`;
    const before = await headerLayout(page, titleButton);
    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, `  ${long}  `);
    assertHeaderLayout(before, await headerLayout(page, titleInput), `${mode} team title editing`);
    await finish(page, titleInput, "Enter", true);
    assert.equal(await writesTo(workPath), 0, "IME confirmation must not rename");
    assert.equal(await page.evaluate(`!!document.querySelector(${JSON.stringify(titleInput)})`), true);
    await finish(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(long)}`, "long team title persisted");
    assert.equal(await writesTo(workPath), 1, "Enter plus blur writes once");

    const longBefore = await headerLayout(page, titleButton);
    await startEdit(titleButton, titleInput);
    assertHeaderLayout(longBefore, await headerLayout(page, titleInput), `${mode} reopening long team title`);
    await draft(page, titleInput, "cancel this title");
    await finish(page, titleInput, "Escape");
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(long)}`, "Escape restores title");
    assert.equal(await writesTo(workPath), 1);
    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, "   ");
    await finish(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(long)}`, "blank title keeps old value");
    assert.equal(await writesTo(workPath), 1);
    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, original);
    await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)}).blur()`);
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(original)}`, "blur restores original through hub");
    assert.equal(await writesTo(workPath), 2);
    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, original);
    await press(page, moreButton, narrow);
    await ready(`document.querySelector(${JSON.stringify(moreButton)})?.getAttribute('aria-expanded') === 'true'`, "more actions opens while renaming");
    await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)})?.blur()`);
    await click(page, moreButton);
    await ready(`document.querySelector(${JSON.stringify(moreButton)})?.getAttribute('aria-expanded') === 'false'`, "more actions closed");
    await ready(`!document.querySelector(${JSON.stringify(titleInput)})`, "unchanged title edit closed");
    assert.equal(await writesTo(workPath), 2);

    // The agent-name endpoint is asynchronous and can reject a name. A failed submission
    // must keep its draft and report the real error, then permit a corrected submission.
    const nameButton = `${titles} > .name-button`;
    const namePath = `/v1/agents/${fixture.member.id}/name`;
    await open(`#/s/${fixture.member.id}`, nameButton);
    await ready(`document.querySelector(${JSON.stringify(nameButton)})?.textContent === ${JSON.stringify(fixture.member.name)}`, "member title shown");
    const nameBefore = await headerLayout(page, nameButton);
    await startEdit(nameButton, titleInput);
    assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)}).maxLength`), 32);
    assertHeaderLayout(nameBefore, await headerLayout(page, titleInput), `${mode} agent name editing`);
    await draft(page, titleInput, "1invalid");
    await finish(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(titleInput)})?.getAttribute('aria-invalid') === 'true'`, "real invalid-name error shown");
    const error = await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)}).title`);
    assert.match(error, /1invalid/);
    assert.equal(await writesTo(namePath), 1, "asynchronous Enter plus blur writes once");
    assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)}).value`), "1invalid");
    await page.evaluate(`(() => { const input = document.querySelector(${JSON.stringify(titleInput)}); input.focus(); input.blur(); })()`);
    assert.equal(await writesTo(namePath), 1, "a rejected draft is not resubmitted by a trailing blur");
    const newName = `Context Member ${narrow ? "Narrow" : "Wide"}`;
    await draft(page, titleInput, newName);
    await finish(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(nameButton)})?.textContent === ${JSON.stringify(newName)}`, "agent retry persisted");
    assert.equal(await writesTo(namePath), 2);
    await startEdit(nameButton, titleInput);
    await draft(page, titleInput, fixture.member.name);
    await finish(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(nameButton)})?.textContent === ${JSON.stringify(fixture.member.name)}`, "original member name restored");
    assert.equal(await writesTo(namePath), 3);

    // List rename uses the topic endpoint for ordinary conversations.
    if (narrow) {
      await click(page, `${head} button[aria-label="返回对话列表"]`);
      await ready(`document.querySelector('.frame')?.dataset.screen === 'list'`, "conversation list visible");
    }
    const row = `[data-row-key="agent:${solo.id}"]`;
    const listInput = `${row} input`;
    const topicPath = `/v1/agents/${solo.id}/topic`;
    await ready(`!!document.querySelector(${JSON.stringify(row)})`, "solo list row present");
    const renameRow = async () => {
      await page.evaluate(`document.querySelector(${JSON.stringify(row)}).dispatchEvent(new MouseEvent('contextmenu', {bubbles: true, cancelable: true}))`);
      await ready(`Array.from(document.querySelectorAll('[role="menuitem"]')).some(el => el.textContent.trim() === '重命名')`, "row rename menu");
      await page.evaluate(`Array.from(document.querySelectorAll('[role="menuitem"]')).find(el => el.textContent.trim() === '重命名').click()`);
      await ready(`!!document.querySelector(${JSON.stringify(listInput)})`, "list title editor mounted");
    };
    await renameRow();
    const longTopic = `List title ${mode} ${"普通单聊".repeat(36)}`;
    const newTopic = Array.from(longTopic).slice(0, 120).join("");
    await draft(page, listInput, longTopic);
    assert.equal(await page.evaluate(`(() => {
      const row = document.querySelector(${JSON.stringify(row)});
      const field = document.querySelector(${JSON.stringify(listInput)}).getBoundingClientRect();
      const bounds = row.getBoundingClientRect();
      return field.width > 0 && field.left >= bounds.left && field.right <= bounds.right && document.documentElement.scrollWidth <= innerWidth;
    })()`), true, "Long list title editor remains inside its row");
    await finish(page, listInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(row)})?.innerText.includes(${JSON.stringify(newTopic)})`, "list rename persisted");
    assert.equal(await writesTo(topicPath), 1);
    await renameRow();
    await draft(page, listInput, solo.topic);
    await finish(page, listInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(row)})?.innerText.includes(${JSON.stringify(solo.topic)})`, "original solo topic restored");
    assert.equal(await writesTo(topicPath), 2);
  } finally {
    await page.evaluate(`window.fetch = window.__titleEditorCalls.fetch; delete window.__titleEditorCalls;`);
  }
  console.log(`[PASS] Real-Hub ${mode} title editor — bounded header and controls, IME, cancel, blur, single async write, actual rejection/retry and list rename`);
}
