import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { hubRequest, waitUntil } from "./harness.mjs";

const valueSelector = "[data-setting-value]";
const rowSelector = "[data-setting-row]";

/** Exercise persisted model IDs and a real paired client through the built GUI and Hub APIs. */
export async function createSettingRowFixture(hub) {
  const account = "setting-row-" + randomUUID().slice(0, 8);
  const models = [
    "long-model-" + "unbrokenidentifier".repeat(12),
    "http://[2001:db8:1234:5678:90ab:cdef:1234:5678]:8443/" + "model-path-".repeat(12),
  ];
  const deviceName = "[2001:db8:1234:5678:90ab:cdef:1234:5678]:8443";
  const headers = { token: hub.token };
  const created = await hubRequest(hub.port, "POST", "/v1/accounts", {
    ...headers,
    body: {
      id: account, provider: "claude", label: account,
      api: { base_url: "http://127.0.0.1:1/v1", key: "fixture-only", models },
    },
  });
  assert.equal(created.status, 201, created.text);
  const paired = await hubRequest(hub.port, "POST", "/v1/devices", {
    ...headers, body: { name: deviceName, level: "read", os: "ios" },
  });
  assert.equal(paired.status, 200, paired.text);
  const info = await hubRequest(hub.port, "GET", "/v1/info", headers);
  assert.equal(info.status, 200, info.text);
  const { version, commit } = info.json();
  return { account, models, deviceName, deviceId: paired.json().device.id, version, commit };
}

export async function removeSettingRowFixture(hub, fixture) {
  for (const path of ["/v1/devices/" + fixture.deviceId, "/v1/accounts/" + fixture.account]) {
    const response = await hubRequest(hub.port, "DELETE", path, { token: hub.token });
    assert.equal(response.status, path.includes("/devices/") ? 200 : 204, response.text);
  }
}

async function verifyRows(page, expectedValues = [], constrainedWidth) {
  const result = await page.evaluate(`(() => {
    const rows = [...document.querySelectorAll(${JSON.stringify(rowSelector)})];
    const expected = ${JSON.stringify(expectedValues)};
    const cards = [...new Set(rows.map(row => row.closest(".setting-card")).filter(Boolean))];
    const originals = cards.map(card => card.style.maxWidth);
    if (${JSON.stringify(constrainedWidth ?? null)}) {
      for (const card of cards) card.style.maxWidth = ${JSON.stringify(constrainedWidth ?? "")} + "px";
    }
    const box = el => el.getBoundingClientRect();
    const inside = (outer, inner) => inner.width > 0 && inner.height > 0 &&
      inner.left >= outer.left - 1 && inner.right <= outer.right + 1 &&
      inner.top >= outer.top - 1 && inner.bottom <= outer.bottom + 1;
    const overlap = (a, b) => Math.min(a.right, b.right) - Math.max(a.left, b.left) > 1 &&
      Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 1;
    const failures = [];
    const values = [];
    let actions = 0, wrapped = 0;
    try {
      for (const row of rows) {
        const bounds = box(row);
        const card = row.closest(".setting-card");
        if (card && !inside(box(card), bounds)) failures.push("row outside its card: " + row.innerText);
        const body = row.querySelector(":scope > [data-setting-body]");
        const label = body.querySelector("[data-setting-label]");
        const value = row.querySelector(${JSON.stringify(valueSelector)});
        const control = row.querySelector(":scope > [data-setting-control]");
        for (const track of [body, label, value, control].filter(Boolean)) {
          if (!inside(bounds, box(track)) || track.scrollWidth > track.clientWidth + 1) failures.push("track overflow: " + row.innerText);
        }
        if (value) values.push(value.innerText);
        for (const textTrack of [label, value].filter(Boolean)) {
          const walk = document.createTreeWalker(textTrack, NodeFilter.SHOW_TEXT);
          for (let node = walk.nextNode(); node; node = walk.nextNode()) {
            if (!node.textContent.trim()) continue;
            const range = document.createRange();
            range.selectNodeContents(node);
            for (const rect of range.getClientRects()) {
              if (!inside(box(textTrack), rect)) failures.push("clipped setting text: " + node.textContent);
            }
          }
        }
        if (value && !body.contains(value) && (overlap(box(body), box(value)) || (control && overlap(box(control), box(value))))) {
          failures.push("value overlaps another track: " + row.innerText);
        }
        if (control) {
          if (overlap(box(body), box(control))) failures.push("body overlaps controls: " + row.innerText);
          if (box(control).top >= box(body).bottom - 1) wrapped++;
          const buttons = [...control.querySelectorAll("button, select, input:not([hidden])")].filter(el => box(el).width > 0);
          for (const [i, button] of buttons.entries()) {
            const r = box(button);
            if (!inside(box(control), r) || buttons.slice(i + 1).some(other => overlap(r, box(other)))) {
              failures.push("control overflow/overlap: " + row.innerText);
            }
          }
          for (const button of buttons) {
            if (!button.disabled) {
              actions++;
              button.scrollIntoView({block: "center", inline: "nearest"});
              const b = box(button);
              if (!button.contains(document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2))) {
                failures.push("unclickable control: " + (button.ariaLabel || button.textContent));
              }
            }
          }
        }
      }
      return {
        count: rows.length, actions, wrapped, failures,
        missing: expected.filter(text => !values.some(value => value.includes(text))),
        overflow: document.documentElement.scrollWidth > innerWidth || document.body.scrollWidth > innerWidth,
      };
    } finally {
      cards.forEach((card, i) => { card.style.maxWidth = originals[i]; });
    }
  })()`);
  assert.ok(result.count > 0, JSON.stringify(result));
  assert.deepEqual(result.failures, [], JSON.stringify(result));
  assert.deepEqual(result.missing, [], JSON.stringify(result));
  assert.equal(result.overflow, false, JSON.stringify(result));
  return result;
}

async function openRoute(page, hash, ready, errors) {
  await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
  await waitUntil(page, ready, hash + " settings ready", 15_000, errors);
  await page.evaluate("document.fonts.ready.then(() => true)");
}

async function verifyModelToggle(page, hub, model, errors) {
  const headers = { token: hub.token };
  const readPlugin = async () => {
    const response = await hubRequest(hub.port, "GET", "/v1/plugins", headers);
    assert.equal(response.status, 200, response.text);
    return response.json().plugins.find(plugin => plugin.name === "claude");
  };
  const plugin = await readPlugin();
  assert.ok(plugin);
  const oldSelection = plugin.selection;
  const wasEnabled = plugin.models.includes(model);
  const control = `[aria-label="${wasEnabled ? "关闭" : "打开"} ${model}"]`;
  try {
    const point = await page.evaluate(`(() => {
      const button = document.querySelector(${JSON.stringify(control)});
      button.scrollIntoView({block: "center"});
      const rect = button.getBoundingClientRect();
      const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
      return {x, y, hit: button.contains(document.elementFromPoint(x, y))};
    })()`);
    assert.ok(point.hit, JSON.stringify(point));
    await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: point.x, y: point.y }] });
    await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    const switched = `[aria-label="${wasEnabled ? "打开" : "关闭"} ${model}"]`;
    await waitUntil(page, `!!document.querySelector(${JSON.stringify(switched)})`, "Model toggle responded to touch", 10_000, errors);
    for (let attempt = 0; attempt < 40; attempt++) {
      if ((await readPlugin()).models.includes(model) !== wasEnabled) return;
      await new Promise(resolve => setTimeout(resolve, 250));
    }
    assert.fail("Model toggle did not persist through the real Hub API");
  } finally {
    const restored = await hubRequest(hub.port, "POST", "/v1/plugins/claude/models", {
      ...headers, body: { selection: oldSelection },
    });
    assert.equal(restored.status, 200, restored.text);
  }
}

/**
 * For CI owner: call once on the connected real-Hub CDP page, after creating the fixture.
 * Restores viewport emulation, original font data attribute and hash after the matrix.
 */
export async function verifySettingRows(page, hub, fixture, errors = []) {
  const original = await page.evaluate("({ hash: location.hash, font: document.documentElement.dataset.fontSize, width: innerWidth, height: innerHeight, touch: navigator.maxTouchPoints > 0 })");
  try {
    for (const [width, height] of [[1280, 800], [320, 844], [390, 844], [844, 390]]) {
      const mobile = width !== 1280;
      await page.send("Emulation.setDeviceMetricsOverride", {
        width, height, deviceScaleFactor: 1, mobile, screenWidth: width, screenHeight: height,
        screenOrientation: { type: width > height ? "landscapePrimary" : "portraitPrimary", angle: width > height ? 90 : 0 },
      });
      await page.send("Emulation.setTouchEmulationEnabled", { enabled: mobile });
      await waitUntil(page, `innerWidth === ${width} && innerHeight === ${height}`, "Requested settings viewport", 5_000, errors);
      for (const font of ["md", "xl"]) {
        await openRoute(page, "#/settings/preferences", '!!document.querySelector(\'[aria-label="字体大小"]\')', errors);
        await page.evaluate(`new Promise(resolve => {
          document.documentElement.dataset.fontSize = ${JSON.stringify(font)};
          requestAnimationFrame(() => requestAnimationFrame(resolve));
        })`);
        const version = "v" + fixture.version + (fixture.commit ? " · " + fixture.commit : "");
        await waitUntil(page, `[...document.querySelectorAll(${JSON.stringify(valueSelector)})].some(value => value.textContent.includes(${JSON.stringify(version)}))`, "Hub version loaded", 15_000, errors);
        const natural = await verifyRows(page, [version]);
        assert.ok(natural.actions >= 7, JSON.stringify(natural));
        if (!mobile) {
          const constrained = await verifyRows(page, [version], 240);
          assert.ok(constrained.wrapped > 0, JSON.stringify(constrained));
        }

        await openRoute(page, "#/settings/device", `document.body.innerText.includes(${JSON.stringify(fixture.deviceName)})`, errors);
        const clients = await verifyRows(page);
        assert.ok(clients.actions > 0, JSON.stringify(clients));

        await openRoute(page, "#/settings/services", '[...document.querySelectorAll(\'.service-tabs button\')].some(button => button.textContent.trim() === "Claude")', errors);
        await page.evaluate('[...document.querySelectorAll(".service-tabs button")].find(button => button.textContent.trim() === "Claude").click()');
        await waitUntil(page, `!!document.querySelector('section[aria-label="Claude 管理"] [role="tab"]')`, "Claude service tabs", 15_000, errors);
        await page.evaluate('[...document.querySelectorAll("[role=tab]")].find(button => button.textContent.trim().startsWith("模型")).click()');
        await waitUntil(page, `[...document.querySelectorAll(${JSON.stringify(valueSelector)})].some(value => value.textContent === ${JSON.stringify(fixture.models[0])})`, "Real account model IDs rendered", 15_000, errors);
        const models = await verifyRows(page, fixture.models);
        assert.ok(models.actions >= fixture.models.length, JSON.stringify(models));
        if (width === 320 && font === "xl") await verifyModelToggle(page, hub, fixture.models[0], errors);

        await page.evaluate('[...document.querySelectorAll("[role=tab]")].find(button => button.textContent.trim() === "代理").click()');
        await waitUntil(page, `!!document.querySelector('[aria-label="默认出口"]')`, "Network settings ready", 10_000, errors);
        await page.evaluate('[...document.querySelectorAll("button")].find(button => button.textContent.trim() === "添加代理").click()');
        const urlInput = 'input[aria-label="代理地址"]';
        await waitUntil(page, `!!document.querySelector(${JSON.stringify(urlInput)})`, "Add proxy form opened", 5_000, errors);
        const url = "http://[2001:db8:1234:5678:90ab:cdef:1234:5678]:8443";
        await page.evaluate(`document.querySelector(${JSON.stringify(urlInput)}).focus()`);
        await page.send("Input.insertText", { text: url });
        assert.equal(await page.evaluate(`document.querySelector(${JSON.stringify(urlInput)}).value`), url);
        await page.evaluate(`document.querySelector(${JSON.stringify(urlInput)}).blur()`);
        const network = await verifyRows(page);
        assert.ok(network.actions >= 3, JSON.stringify(network));
        console.log(`[PASS] Real-Hub SettingRow — ${width}x${height}, ${font}, model IDs/IPv6/URL, version and controls`);
      }
    }
  } finally {
    await page.send("Emulation.setDeviceMetricsOverride", { width: original.width, height: original.height, deviceScaleFactor: 1, mobile: original.touch });
    await page.send("Emulation.setTouchEmulationEnabled", { enabled: original.touch });
    await page.evaluate(`(() => {
      const original = ${JSON.stringify(original)};
      if (original.font === undefined) delete document.documentElement.dataset.fontSize;
      else document.documentElement.dataset.fontSize = original.font;
      location.hash = original.hash;
    })()`);
  }
}
