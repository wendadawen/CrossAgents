import assert from "node:assert/strict";
import { hubRequest, waitUntil } from "./harness.mjs";

const head = ".ca-chat-head";
const titles = `${head} .ca-chat-titles`;
const titleInput = `${titles} > input.title-editor-primary`;
const titleButton = `${titles} > button.ca-chat-title.name-button`;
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
const focused = (page, selector) => page.evaluate(`document.hasFocus() && document.activeElement === document.querySelector(${JSON.stringify(selector)})`);

async function focusInput(page, selector) {
  await page.evaluate(`document.querySelector(${JSON.stringify(selector)}).focus()`);
  assert.equal(await focused(page, selector), true, `${selector} owns browser focus`);
}

async function draft(page, selector, value) {
  await focusInput(page, selector);
  await page.evaluate(`document.activeElement.select()`);
  await page.send("Input.insertText", { text: value });
  assert.equal(await focused(page, selector), true, "Typing must leave focus in the editor");
  assert.equal(await page.evaluate(`document.activeElement.value`), value, "Browser input reached the editor");
}

async function keyPress(page, key) {
  const windowsVirtualKeyCode = { Enter: 13, Escape: 27, Tab: 9 }[key];
  const params = { key, code: key, windowsVirtualKeyCode };
  await page.send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...params });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", ...params });
}

async function blurFocused(page, selector) {
  assert.equal(await focused(page, selector), true, `Cannot blur an unfocused ${selector}`);
  await page.evaluate(`(() => {
    window.__titleEditorCalls.focusout = false;
    document.activeElement.addEventListener('focusout', event => {
      window.__titleEditorCalls.focusout = event.isTrusted;
    }, {once: true});
  })()`);
  await keyPress(page, "Tab");
  assert.equal(await page.evaluate(`window.__titleEditorCalls.focusout`), true, "Tab generated a native focusout on the editor");
  assert.equal(await focused(page, selector), false, "Focus moved out of the editor");
}

async function pressEditorKey(page, selector, key, composing = false) {
  assert.equal(await focused(page, selector), true, `${key} must target the focused editor`);
  if (composing) {
    await page.evaluate(`document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {key: ${JSON.stringify(key)}, bubbles: true, cancelable: true, isComposing: true}))`);
    return;
  }
  await keyPress(page, key);
}

/** Exercise the production React controls, real computed layout and real Hub mutations. */
export async function verifyTitleEditor(page, fixture, solo, narrow, consoleErrors = []) {
  const mode = narrow ? "narrow" : "wide";
  const ready = (expr, label) => waitUntil(page, expr, `${mode} ${label}`, 10_000, consoleErrors);
  const open = async (hash, selector, expectedTitle) => {
    await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
    await ready(`location.hash === ${JSON.stringify(hash)} && document.querySelector(${JSON.stringify(selector)})?.textContent === ${JSON.stringify(expectedTitle)}`, `open ${hash} with its saved title`);
    await ready(`!document.querySelector('.frame-main')?.getAnimations().some(a => a.playState === 'running')`, "page navigation settled");
  };
  await page.send("Page.bringToFront");
  await ready(`document.hasFocus()`, "browser document focused");
  // Observe real Hub calls. For a rejection case only, send an invalid body to the same
  // endpoint and hold its real HTTP response so the editor's pending state can be inspected.
  await page.evaluate(`(() => {
    const fetch = window.fetch;
    const writes = [];
    const calls = window.__titleEditorCalls = {fetch, writes};
    window.fetch = (...args) => {
      if (args[1]?.method === 'POST') {
        const path = new URL(String(args[0]), location.href).pathname;
        writes.push(path);
        const rejection = calls.rejection;
        if (rejection?.path === path && !rejection.sent) {
          rejection.sent = true;
          const init = {...args[1], body: JSON.stringify(rejection.body)};
          return fetch.call(window, args[0], init).then(async response => {
            rejection.status = response.status;
            await rejection.released;
            return response;
          });
        }
      }
      return fetch.apply(window, args);
    };
  })()`);
  const writesTo = (path) => page.evaluate(`window.__titleEditorCalls.writes.filter(path => path === ${JSON.stringify(path)}).length`);
  const startEdit = async (button, input) => {
    await press(page, button, narrow);
    await ready(`!!document.querySelector(${JSON.stringify(input)})`, "editor mounted");
    if (narrow) assert.equal(await page.evaluate(`document.activeElement === document.querySelector(${JSON.stringify(input)})`), false, "Touch rename must not force the keyboard up");
    else assert.equal(await focused(page, input), true, "Pointer rename focuses the editor");
  };
  const rejectSave = async (path, body, input, expectedDraft, errorPattern) => {
    const before = await writesTo(path);
    await page.evaluate(`(() => {
      const rejection = {path: ${JSON.stringify(path)}, body: ${JSON.stringify(body)}};
      rejection.released = new Promise(resolve => { rejection.release = resolve; });
      window.__titleEditorCalls.rejection = rejection;
    })()`);
    const el = `document.querySelector(${JSON.stringify(input)})`;
    try {
      await pressEditorKey(page, input, "Enter");
      await ready(`window.__titleEditorCalls.rejection.status >= 400`, "real Hub rejected save");
      assert.equal(await page.evaluate(`${el}?.getAttribute('aria-busy')`), "true", "Editor remains pending until the API completes");
      assert.equal(await page.evaluate(`${el}?.readOnly`), true);
      await blurFocused(page, input);
      assert.equal(await writesTo(path), before + 1, "Enter plus blur sends one pending mutation");
    } finally {
      await page.evaluate("window.__titleEditorCalls.rejection.release()");
    }
    await ready(`${el}?.getAttribute('aria-invalid') === 'true' && !${el}.readOnly`, "failed save permits retry");
    assert.equal(await page.evaluate(`${el}.value`), expectedDraft);
    const error = await page.evaluate("document.querySelector('.title-editor-error[role=alert]')?.textContent");
    assert.match(error, errorPattern);
    await focusInput(page, input);
    await blurFocused(page, input);
    assert.equal(await writesTo(path), before + 1, "A failed draft is not resubmitted by blur");
    await focusInput(page, input);
    await pressEditorKey(page, input, "Enter");
    await ready(`!${el}`, "successful retry closes the editor");
    assert.equal(await writesTo(path), before + 2, "Explicit retry saves the same draft once");
  };
  try {
    const workPath = `/v1/works/${fixture.work}/title`;
    const workTitle = async () => {
      const { hub, work } = fixture;
      const response = await hubRequest(hub.port, "GET", `/v1/works/${work}`, { token: hub.token });
      assert.equal(response.status, 200, response.text);
      return response.json().work.title;
    };
    const agentRecord = async (id) => {
      const { hub } = fixture;
      const response = await hubRequest(hub.port, "GET", "/v1/agents", { token: hub.token });
      assert.equal(response.status, 200, response.text);
      const agent = response.json().agents.find(agent => agent.id === id);
      assert.ok(agent, `Agent ${id} exists in the Hub`);
      return agent;
    };
    const original = await workTitle();
    await open(`#/work/${fixture.work}/${fixture.second.id}`, titleButton, original);
    if (narrow) await ready(`!!document.querySelector(${JSON.stringify(progressButton)})`, "inline round progress present");
    const long = `${mode} ${"团队重命名长标题".repeat(25)}`;
    const before = await headerLayout(page, titleButton);
    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, `  ${long}  `);
    assertHeaderLayout(before, await headerLayout(page, titleInput), `${mode} team title editing`);
    await pressEditorKey(page, titleInput, "Enter", true);
    assert.equal(await writesTo(workPath), 0, "IME confirmation must not rename");
    assert.equal(await page.evaluate(`!!document.querySelector(${JSON.stringify(titleInput)})`), true);
    await rejectSave(workPath, { title: "" }, titleInput, `  ${long}  `, /团队名称不能为空/);
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(long)}`, "long team title persisted");
    assert.equal(await workTitle(), long);
    await ready("document.body.innerText.includes('已更新团队名称')", "successful team rename toast");
    assert.equal(await writesTo(workPath), 2);

    const longBefore = await headerLayout(page, titleButton);
    await startEdit(titleButton, titleInput);
    assertHeaderLayout(longBefore, await headerLayout(page, titleInput), `${mode} reopening long team title`);
    await draft(page, titleInput, "cancel this title");
    await pressEditorKey(page, titleInput, "Escape");
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(long)}`, "Escape restores title");
    assert.equal(await writesTo(workPath), 2);
    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, "   ");
    await pressEditorKey(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(long)}`, "blank title keeps old value");
    assert.equal(await writesTo(workPath), 2);
    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, original);
    await blurFocused(page, titleInput);
    assert.equal(await writesTo(workPath), 3, "Native focusout submits the changed title once");
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(original)}`, "blur restores original through hub");
    assert.equal(await workTitle(), original);
    assert.equal(await writesTo(workPath), 3);
    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, original);
    await press(page, moreButton, narrow);
    await ready(`document.querySelector(${JSON.stringify(moreButton)})?.getAttribute('aria-expanded') === 'true'`, "more actions opens while renaming");
    await click(page, moreButton);
    await ready(`document.querySelector(${JSON.stringify(moreButton)})?.getAttribute('aria-expanded') === 'false'`, "more actions closed");
    // Touch may leave the editor focused after opening the menu. Explicitly move
    // focus to the menu button after closing it to finish the unchanged edit.
    await page.evaluate(`document.querySelector(${JSON.stringify(moreButton)}).focus()`);
    await ready(`!document.querySelector(${JSON.stringify(titleInput)})`, "unchanged title edit closed");
    assert.equal(await writesTo(workPath), 3);

    // The agent-name endpoint is asynchronous and can reject a name. A failed submission
    // must keep its draft and report the real error, then permit a corrected submission.
    const nameButton = `${titles} > .name-button`;
    const namePath = `/v1/agents/${fixture.member.id}/name`;
    await open(`#/s/${fixture.member.id}`, nameButton, fixture.member.name);
    const nameBefore = await headerLayout(page, nameButton);
    await startEdit(nameButton, titleInput);
    assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)}).maxLength`), 32);
    assertHeaderLayout(nameBefore, await headerLayout(page, titleInput), `${mode} agent name editing`);
    await draft(page, titleInput, "1invalid");
    await pressEditorKey(page, titleInput, "Enter");
    await blurFocused(page, titleInput);
    await ready(`document.querySelector(${JSON.stringify(titleInput)})?.getAttribute('aria-invalid') === 'true'`, "real invalid-name error shown");
    const error = await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)}).getAttribute('aria-description')`);
    assert.match(error, /1invalid/);
    assert.equal(await writesTo(namePath), 1, "asynchronous Enter plus blur writes once");
    assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)}).value`), "1invalid");
    await focusInput(page, titleInput);
    await blurFocused(page, titleInput);
    assert.equal(await writesTo(namePath), 1, "a rejected draft is not resubmitted by a trailing blur");
    const newName = `Context Member ${narrow ? "Narrow" : "Wide"}`;
    await draft(page, titleInput, newName);
    await pressEditorKey(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(nameButton)})?.textContent === ${JSON.stringify(newName)}`, "agent retry persisted");
    assert.equal((await agentRecord(fixture.member.id)).name, newName);
    assert.equal(await writesTo(namePath), 2);
    await startEdit(nameButton, titleInput);
    await draft(page, titleInput, fixture.member.name);
    await pressEditorKey(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(nameButton)})?.textContent === ${JSON.stringify(fixture.member.name)}`, "original member name restored");
    assert.equal((await agentRecord(fixture.member.id)).name, fixture.member.name);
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
    const renameRow = async (target = row) => {
      await page.evaluate(`document.querySelector(${JSON.stringify(target)}).dispatchEvent(new MouseEvent('contextmenu', {bubbles: true, cancelable: true}))`);
      await ready(`Array.from(document.querySelectorAll('[role="menuitem"]')).some(el => el.textContent.trim() === '重命名')`, "row rename menu");
      await page.evaluate(`Array.from(document.querySelectorAll('[role="menuitem"]')).find(el => el.textContent.trim() === '重命名').click()`);
      await ready(`!!document.querySelector(${JSON.stringify(`${target} input`)})`, "list title editor mounted");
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
    await rejectSave(topicPath, { topic: 123 }, listInput, longTopic, /topic.*invalid type/i);
    await ready(`document.querySelector(${JSON.stringify(row)})?.innerText.includes(${JSON.stringify(newTopic)})`, "list rename persisted");
    assert.equal((await agentRecord(solo.id)).topic, newTopic);
    assert.equal(await writesTo(topicPath), 2);
    await renameRow();
    await draft(page, listInput, solo.topic);
    await pressEditorKey(page, listInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(row)})?.innerText.includes(${JSON.stringify(solo.topic)})`, "original solo topic restored");
    assert.equal((await agentRecord(solo.id)).topic, solo.topic);
    assert.equal(await writesTo(topicPath), 3);

    const teamRow = `[data-row-key="team:${fixture.work}"]`;
    const teamInput = `${teamRow} input`;
    const teamTitle = `List team title ${mode}`;
    await ready(`document.querySelector(${JSON.stringify(teamRow)})?.innerText.includes(${JSON.stringify(original)})`, "restored team list title present");
    await renameRow(teamRow);
    await draft(page, teamInput, teamTitle);
    await rejectSave(workPath, { title: "" }, teamInput, teamTitle, /团队名称不能为空/);
    await ready(`document.querySelector(${JSON.stringify(teamRow)})?.innerText.includes(${JSON.stringify(teamTitle)})`, "list team rename persisted");
    assert.equal(await workTitle(), teamTitle);
    await renameRow(teamRow);
    await draft(page, teamInput, original);
    await pressEditorKey(page, teamInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(teamRow)})?.innerText.includes(${JSON.stringify(original)})`, "original team list title restored");
    assert.equal(await workTitle(), original);
    assert.equal(await writesTo(workPath), 6);
  } finally {
    await page.evaluate(`window.fetch = window.__titleEditorCalls.fetch; delete window.__titleEditorCalls;`);
  }
  console.log(`[PASS] Real-Hub ${mode} title editor — bounded header and controls, IME, cancel, blur, single async write, actual rejection/retry and list rename`);
}
