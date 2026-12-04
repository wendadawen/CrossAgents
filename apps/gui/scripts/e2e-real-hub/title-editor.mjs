import assert from "node:assert/strict";
import { hubRequest, TOOL_CONTROL, waitUntil } from "./harness.mjs";

const head = ".ca-chat-head";
const titles = `${head} .ca-chat-titles`;
const titleInput = `${titles} > input.title-editor-primary`;
const titleButton = `${titles} > button.ca-chat-title.name-button`;
const moreButton = `${head} button[aria-label="更多操作"]`;
const inlineProgress = `${titles} > [role="img"][aria-label]`;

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
    const progress = document.querySelector(${JSON.stringify(inlineProgress)});
    const status = head.querySelector('[role="status"]');
    const tool = document.querySelector(${JSON.stringify(TOOL_CONTROL)});
    const more = document.querySelector(${JSON.stringify(moreButton)});
    const centerHit = el => {
      if (!el) return null;
      const r = box(el);
      return document.elementFromPoint(r.left + r.width/2, r.top + r.height/2);
    };
    const hittable = el => !!el && el.contains(centerHit(el));
    const progressHit = centerHit(progress);
    return {head: box(head), titles: box(titles), title: box(title), progress: box(progress), status: box(status), tool: box(tool), more: box(more),
      progressText: progress?.innerText.trim(), progressUnobscured: progress ? progress.contains(progressHit) : true,
      progressHit: progressHit && {tag: progressHit.tagName, role: progressHit.getAttribute('role'), className: progressHit.getAttribute('class'), box: box(progressHit)},
      titleHittable: hittable(title), titleFocused: document.activeElement === title,
      toolHittable: hittable(tool), moreHittable: hittable(more),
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
  assert.ok(before.titleHittable && editing.titleHittable, details);
  assert.ok(editing.moreHittable && editing.toolHittable && before.progressUnobscured && editing.progressUnobscured, details);
  for (const key of ["progress", "status", "tool", "more"]) {
    if (!before[key]) continue;
    assert.ok(editing[key] && contains(editing.head, editing[key]), details);
    assert.ok(close(before[key].top, editing[key].top) && close(before[key].left, editing[key].left), details);
  }
  if (editing.progress) {
    assert.ok(editing.title.bottom <= editing.progress.top + 1 && contains(editing.titles, editing.progress), details);
    assert.equal(editing.progressText, before.progressText, details);
  }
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
  const waitForInlineProgress = async (count) => {
    const progress = `document.querySelector(${JSON.stringify(inlineProgress)})`;
    await ready(`(() => {
      const el = ${progress};
      return !!el && el.innerText.trim() === ${JSON.stringify(count)} &&
        [${JSON.stringify(count)}, ${JSON.stringify(`${count} · 等你`)}].includes(el.getAttribute('aria-label'));
    })()`, `inline round progress ${count}`);
    assert.equal(await page.evaluate(`(() => {
      const el = ${progress};
      const controls = 'button, a[href], [role="button"], [aria-expanded], [tabindex]';
      return el.tabIndex < 0 && !el.matches(controls) && !el.querySelector(controls);
    })()`), true, "Inline round progress is a passive summary");
    assert.equal(await page.evaluate(`document.querySelectorAll(${JSON.stringify(TOOL_CONTROL)}).length`), 1, "The shared tool control is the header's single sidebar entry");
  };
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
  const setFixtureTopic = async (id, topic) => {
    const { hub } = fixture;
    const response = await hubRequest(hub.port, "POST", `/v1/agents/${id}/topic`, { token: hub.token, body: { topic } });
    assert.equal(response.status, 200, response.text);
  };
  const topicsToRestore = [];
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
    const originalSolo = await agentRecord(solo.id);
    const originalLead = await agentRecord(fixture.lead.id);
    const originalMember = await agentRecord(fixture.member.id);
    // Both team sessions have a persisted historical topic. It must not replace either
    // the Work title or the member's independent identity on any round route.
    const leadTopic = `Historical lead topic ${mode}`;
    const memberTopic = `Historical member topic ${mode}`;
    topicsToRestore.push([originalLead.id, originalLead.topic], [originalMember.id, originalMember.topic]);
    await setFixtureTopic(originalLead.id, leadTopic);
    await setFixtureTopic(originalMember.id, memberTopic);
    assert.equal((await agentRecord(originalLead.id)).topic, leadTopic);
    assert.equal((await agentRecord(originalMember.id)).topic, memberTopic);
    await open(`#/work/${fixture.work}/${fixture.second.id}`, titleButton, original);
    // The second round has two unaccepted tasks after the shared tool-pane exercise.
    if (narrow) await waitForInlineProgress("0/2 完成");
    const long = `${mode} ${"团队重命名长标题".repeat(25)}`;
    const before = await headerLayout(page, titleButton);
    await startEdit(titleButton, titleInput);
    assertHeaderLayout(before, await headerLayout(page, titleInput), `${mode} team title editor mounted`);
    await focusInput(page, titleInput);
    assertHeaderLayout(before, await headerLayout(page, titleInput), `${mode} team title editor focused`);
    await draft(page, titleInput, `  ${long}  `);
    assertHeaderLayout(before, await headerLayout(page, titleInput), `${mode} team title editing`);
    await pressEditorKey(page, titleInput, "Enter", true);
    assert.equal(await writesTo(workPath), 0, "IME confirmation must not rename");
    assert.equal(await page.evaluate(`!!document.querySelector(${JSON.stringify(titleInput)})`), true);
    await rejectSave(workPath, { title: "" }, titleInput, `  ${long}  `, /团队名称不能为空/);
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(long)}`, "long team title persisted");
    assert.equal(await workTitle(), long);
    assert.equal((await agentRecord(originalLead.id)).name, originalLead.name);
    assert.equal((await agentRecord(originalLead.id)).topic, leadTopic);
    assert.equal((await agentRecord(originalMember.id)).name, originalMember.name);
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
    await keyPress(page, "Escape");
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
    await open(`#/s/${fixture.member.id}/round/${fixture.first.id}`, nameButton, originalMember.name);
    assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(nameButton)})?.textContent`), originalMember.name);
    if (narrow) await waitForInlineProgress("0/1 完成");
    await open(`#/s/${fixture.member.id}`, nameButton, originalMember.name);
    if (narrow) await waitForInlineProgress("0/2 完成");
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
    assert.equal((await agentRecord(fixture.member.id)).topic, memberTopic);
    assert.equal(await workTitle(), original);
    assert.equal(await writesTo(`/v1/agents/${fixture.member.id}/topic`), 0);
    assert.equal(await writesTo(namePath), 2);
    await startEdit(nameButton, titleInput);
    await draft(page, titleInput, originalMember.name);
    await pressEditorKey(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(nameButton)})?.textContent === ${JSON.stringify(originalMember.name)}`, "original member name restored");
    assert.equal((await agentRecord(fixture.member.id)).name, originalMember.name);
    assert.equal(await writesTo(namePath), 3);

    const row = `[data-row-key="agent:${solo.id}"]`;
    const listInput = `${row} input`;
    const topicPath = `/v1/agents/${solo.id}/topic`;
    const soloHash = `#/s/${solo.id}`;
    const soloDisplay = originalSolo.topic || "新对话";
    const headerTopic = `Header title ${mode} ${"单聊标题".repeat(20)}`;
    const showList = async () => {
      if (narrow) {
        await click(page, `${head} button[aria-label="返回对话列表"]`);
        await ready(`document.querySelector('.frame')?.dataset.screen === 'list'`, "conversation list visible");
      }
      await ready(`!!document.querySelector(${JSON.stringify(row)})`, "solo list row present");
    };
    const rowHas = async (expected) => ready(`document.querySelector(${JSON.stringify(row)})?.innerText.includes(${JSON.stringify(expected)})`, `list shows ${expected}`);
    const renameRow = async (target = row) => {
      await page.evaluate(`document.querySelector(${JSON.stringify(target)}).scrollIntoView({block: 'nearest'})`);
      const rowPoint = `(() => {
        const el = document.querySelector(${JSON.stringify(target)});
        const {left, top, width, height} = el.getBoundingClientRect();
        const x = left + width/2, y = top + height/2;
        return {x, y, hit: el.contains(document.elementFromPoint(x, y))};
      })()`;
      await ready(`${rowPoint}.hit`, "List rename row is reachable in the real viewport");
      const point = await page.evaluate(rowPoint);
      const menuReady = `Array.from(document.querySelectorAll('[role="menuitem"]')).some(el => el.textContent.trim() === '重命名')`;
      const {x, y} = point;
      if (narrow) {
        await page.send("Input.dispatchTouchEvent", {type: "touchStart", touchPoints: [{x, y}]});
        try {
          await ready(menuReady, "touch long press opens row menu");
        } finally {
          await page.send("Input.dispatchTouchEvent", {type: "touchEnd", touchPoints: []});
        }
      } else {
        await page.send("Input.dispatchMouseEvent", {type: "mousePressed", x, y, button: "right", clickCount: 1});
        await page.send("Input.dispatchMouseEvent", {type: "mouseReleased", x, y, button: "right", clickCount: 1});
      }
      await ready(menuReady, "row rename menu");
      await page.evaluate(`Array.from(document.querySelectorAll('[role="menuitem"]')).find(el => el.textContent.trim() === '重命名').click()`);
      await ready(`!!document.querySelector(${JSON.stringify(`${target} input`)})`, "list title editor mounted");
    };

    // The solo header and list edit the same persisted topic, independent of Agent.name.
    await open(soloHash, titleButton, soloDisplay);
    const soloBefore = await headerLayout(page, titleButton);
    await startEdit(titleButton, titleInput);
    assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)}).value`), originalSolo.topic ?? "");
    await draft(page, titleInput, headerTopic);
    assertHeaderLayout(soloBefore, await headerLayout(page, titleInput), `${mode} solo title editing`);
    await pressEditorKey(page, titleInput, "Enter", true);
    assert.equal(await writesTo(topicPath), 0, "IME does not submit a solo topic");
    await pressEditorKey(page, titleInput, "Escape");
    await ready(`!document.querySelector(${JSON.stringify(titleInput)})`, "solo title cancellation");
    assert.equal(await writesTo(topicPath), 0);
    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, headerTopic);
    await blurFocused(page, titleInput);
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(headerTopic)}`, "header save updated the solo topic");
    assert.equal(await writesTo(topicPath), 1);
    assert.equal((await agentRecord(solo.id)).topic, headerTopic);
    await showList();
    await rowHas(headerTopic);

    await renameRow();
    assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(listInput)}).value`), headerTopic);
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
    await rowHas(newTopic);
    assert.equal((await agentRecord(solo.id)).topic, newTopic);
    assert.equal(await writesTo(topicPath), 3);
    await open(soloHash, titleButton, newTopic);

    await startEdit(titleButton, titleInput);
    await draft(page, titleInput, "   ");
    await pressEditorKey(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === '新对话'`, "clearing the header shows the display placeholder");
    assert.equal((await agentRecord(solo.id)).topic, null);
    assert.equal(await writesTo(topicPath), 4);
    await showList();
    await rowHas("新对话");
    await renameRow();
    assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(listInput)}).value`), "", "the placeholder never becomes the editor value");
    await focusInput(page, listInput);
    await pressEditorKey(page, listInput, "Enter");
    await ready(`!document.querySelector(${JSON.stringify(listInput)})`, "empty topic closes as a no-op");
    assert.equal(await writesTo(topicPath), 4);
    await renameRow();
    await draft(page, listInput, headerTopic);
    await pressEditorKey(page, listInput, "Enter");
    await rowHas(headerTopic);
    assert.equal(await writesTo(topicPath), 5);
    await renameRow();
    await draft(page, listInput, "   ");
    await pressEditorKey(page, listInput, "Enter");
    await rowHas("新对话");
    assert.equal((await agentRecord(solo.id)).topic, null);
    assert.equal(await writesTo(topicPath), 6);
    await open(soloHash, titleButton, "新对话");
    await startEdit(titleButton, titleInput);
    assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(titleInput)}).value`), "");
    await draft(page, titleInput, originalSolo.topic);
    await pressEditorKey(page, titleInput, "Enter");
    await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(soloDisplay)}`, "header restored the original solo topic");
    assert.equal((await agentRecord(solo.id)).topic, originalSolo.topic);
    assert.equal((await agentRecord(solo.id)).name, originalSolo.name);
    assert.equal(await writesTo(`/v1/agents/${solo.id}/name`), 0);
    assert.equal(await writesTo(topicPath), 7);
    await showList();
    await rowHas(soloDisplay);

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
    assert.equal((await agentRecord(originalLead.id)).name, originalLead.name);
    assert.equal((await agentRecord(originalLead.id)).topic, leadTopic);
    assert.equal((await agentRecord(originalMember.id)).topic, memberTopic);
    assert.equal((await agentRecord(originalMember.id)).name, originalMember.name);

    // Real browser geometry at compact phone, ordinary phone, landscape touch and large text.
    const viewport = await page.evaluate(`({width: innerWidth, height: innerHeight, font: document.documentElement.dataset.fontSize})`);
    const matrix = narrow ? [[320, 844], [390, 844], [844, 390]] : [[viewport.width, viewport.height]];
    try {
      for (const [width, height] of matrix) {
        if (narrow) {
          await page.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: true, screenWidth: width, screenHeight: height, screenOrientation: { type: width > height ? "landscapePrimary" : "portraitPrimary", angle: width > height ? 90 : 0 } });
          await ready(`innerWidth === ${width} && innerHeight === ${height}`, `${width}x${height} title viewport`);
        }
        for (const font of ["md", "xl"]) {
          await page.evaluate(`new Promise(resolve => {document.documentElement.dataset.fontSize = ${JSON.stringify(font)}; requestAnimationFrame(() => requestAnimationFrame(resolve))})`);
          for (const [hash, expected] of [[soloHash, soloDisplay], [`#/work/${fixture.work}/${fixture.second.id}`, original], [`#/s/${fixture.member.id}`, originalMember.name]]) {
            await open(hash, titleButton, expected);
            if (width < 720 && hash !== soloHash) await waitForInlineProgress("0/2 完成");
            const before = await headerLayout(page, titleButton);
            await startEdit(titleButton, titleInput);
            await draft(page, titleInput, hash.startsWith("#/work/") ? long : "宽窄端标题编辑");
            assertHeaderLayout(before, await headerLayout(page, titleInput), `${width}x${height} ${font} ${hash}`);
            await pressEditorKey(page, titleInput, "Escape");
            await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(expected)}`, "viewport edit cancels without changing identity");
          }
        }
      }
    } finally {
      if (narrow) {
        await page.send("Emulation.setDeviceMetricsOverride", { width: viewport.width, height: viewport.height, deviceScaleFactor: 1, mobile: true, screenWidth: viewport.width, screenHeight: viewport.height, screenOrientation: { type: "portraitPrimary", angle: 0 } });
        await ready(`innerWidth === ${viewport.width} && innerHeight === ${viewport.height}`, "original title viewport restored");
      }
      await page.evaluate(`document.documentElement.dataset.fontSize = ${JSON.stringify(viewport.font)}`);
    }
    assert.equal(await writesTo(topicPath), 7);
    assert.equal(await writesTo(workPath), 6);
    assert.equal(await writesTo(namePath), 3);
  } finally {
    await page.evaluate(`window.fetch = window.__titleEditorCalls.fetch; delete window.__titleEditorCalls;`);
    for (const [id, topic] of topicsToRestore) await setFixtureTopic(id, topic);
  }
  await open(`#/s/${solo.id}`, titleButton, solo.topic || "新对话");
  await page.send("Page.reload");
  await ready(`document.querySelector(${JSON.stringify(titleButton)})?.textContent === ${JSON.stringify(solo.topic || "新对话")}`, "solo title survives real page reload");
  if (narrow) await click(page, `${head} button[aria-label="返回对话列表"]`);
  await ready(`document.querySelector('[data-row-key="agent:${solo.id}"]')?.innerText.includes(${JSON.stringify(solo.topic || "新对话")})`, "list reload reads the same persisted topic");
  console.log(`[PASS] Real-Hub ${mode} title editor — independent identities, bidirectional solo topic and clearing, persisted reload, viewport geometry, IME, cancel, blur and real rejection/retry`);
}
