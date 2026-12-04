// Native IPC boundary exercised through the production Tauri JS bridge in real Chromium.
// Both Hubs, their ACP sessions, authenticated tool requests, SSE and page DOMs are real.
// Chromium iframes stand in for OS child webviews; their per-view channels match Tauri.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { ensureBuiltBundle, hubRequest, resolveHubBinary, sleep, startGuiProxyServer, startRealHub, waitUntil } from "./harness.mjs";

const pageScript = readFileSync(new URL("../../../desktop/src-tauri/src/browser_page.js", import.meta.url), "utf8");

async function startFixtureServer(proxies, runAction) {
  const server = createServer(async (req, res) => {
    const url = req.url || "/";
    if (url === "/fixture-action" && req.method === "POST") {
      try {
        const chunks = [];
        for await (const chunk of req) chunks.push(chunk);
        const { id, action } = JSON.parse(Buffer.concat(chunks).toString("utf8"));
        const result = await runAction(id, action);
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify(result));
      } catch (error) {
        res.writeHead(500, { "content-type": "application/json" });
        res.end(JSON.stringify({ error: String(error) }));
      }
      return;
    }
    if (url.startsWith("/fixture/")) {
      const name = url.split("/").at(-1);
      assert.match(name, /^[a-z-]+$/);
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(`<!doctype html><title>${name}</title><h1>${name}</h1>
        <button id="popup" onclick="window.open('/fixture/popup-a', '_blank')">Open popup</button>`);
      return;
    }
    const target = url.match(/^\/hub\/(\d)(\/v1(?:[/?].*)?)$/);
    const upstream = new URL(proxies[target ? Number(target[1]) : 0].url);
    const relay = request({
      hostname: upstream.hostname, port: upstream.port, path: target ? target[2] : url,
      method: req.method, headers: req.headers,
    }, response => {
      res.writeHead(response.statusCode, response.headers);
      // The live Hub SSE stream may have no events until its 15s heartbeat.
      // Forward its response headers immediately, just like the inner GUI proxy.
      res.flushHeaders();
      response.pipe(res);
    });
    res.on("close", () => relay.destroy());
    relay.on("error", () => res.destroy());
    req.pipe(relay);
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    close: () => new Promise(resolve => { server.close(resolve); server.closeAllConnections(); }),
  };
}

function desktopFixture(hosts) {
  // This function is serialized into the Chromium document by CDP.
  const ids = hosts.map(host => host.id);
  let index = Math.max(0, ids.indexOf(sessionStorage.getItem("browser-fixture-host")));
  const connection = () => ({ activeHostId: ids[index], hosts, clientName: "Browser isolation E2E" });
  const views = new Map();
  const streams = new Set();
  const state = { events: [], streamHost: null };
  window.browserFixture = state;
  class Channel {
    constructor(onmessage) { this.send = onmessage; }
  }
  function close(id) {
    const entry = views.get(id);
    if (!entry) return;
    views.delete(id);
    entry.frame.remove();
    state.events.push(["close", entry.hostId, id]);
  }
  function activeView(id) {
    const entry = views.get(id);
    if (!entry || entry.hostId !== ids[index]) throw new Error("浏览器标签已关闭");
    return entry;
  }
  const visibleViews = () => [...views.values()]
    .filter(({ shown }) => shown)
    .map(({ frame }) => frame.contentDocument?.title);
  state.visibleViews = visibleViews;
  state.liveViews = () => [...views.values()].map(({ frame, hostId }) => [hostId, frame.contentDocument?.title]);
  state.nativePopup = (id, popup) => {
    const opener = views.get(id);
    if (!opener || opener.hostId !== ids[index]) return;
    state.events.push(["popup", opener.hostId, opener.frame.contentDocument.title, popup]);
    opener.events.send({ kind: "open", url: popup.url });
  };
  async function navigate(entry, url) {
    entry.events.send({ kind: "started", url });
    await new Promise(resolve => {
      function loaded() {
        if (entry.frame.contentWindow.location.href !== url) return;
        entry.frame.removeEventListener("load", loaded);
        resolve();
      }
      entry.frame.addEventListener("load", loaded);
      entry.frame.src = url;
    });
    entry.events.send({ kind: "title", title: entry.frame.contentDocument.title });
    entry.events.send({ kind: "finished", url });
  }
  async function invoke(command, args) {
    switch (command) {
      case "connection_get": return connection();
      case "connection_switch_host": {
        for (const stream of streams) stream.abort();
        state.streamHost = null;
        for (const id of views.keys()) close(id);
        index = ids.indexOf(args.hostId);
        sessionStorage.setItem("browser-fixture-host", ids[index]);
        return connection();
      }
      case "hub_request": {
        const response = await fetch(`/hub/${index}${args.path}`, {
          method: args.method,
          headers: args.body === null ? {} : { "content-type": "application/json" },
          body: args.body,
        });
        return { status: response.status, body: await response.text() };
      }
      case "hub_events": {
        const host = ids[index];
        const stream = new AbortController();
        streams.add(stream);
        const query = args.lastId ? `since=${args.lastId}&browser=true` : "live=true&browser=true";
        try {
          const res = await fetch(`/hub/${index}/v1/events?${query}`, { signal: stream.signal });
          if (!res.ok || !res.headers.get("content-type")?.startsWith("text/event-stream")) throw new Error("real Hub event stream failed");
          if (stream.signal.aborted) return;
          state.streamHost = host;
          args.frames.send({ type: "connected" });
          const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
          let buffer = "";
          while (!stream.signal.aborted) {
            const { value, done } = await reader.read();
            if (done) break;
            buffer += value.replace(/\r\n/g, "\n");
            let end;
            while ((end = buffer.indexOf("\n\n")) >= 0) {
              const lines = buffer.slice(0, end).split("\n");
              buffer = buffer.slice(end + 2);
              const data = lines.filter(line => line.startsWith("data: ")).map(line => line.slice(6)).join("\n");
              const id = lines.find(line => line.startsWith("id: "))?.slice(4);
              if (data) args.frames.send({ type: "event", data, id: id ?? "" });
            }
          }
        } finally { streams.delete(stream); }
        return;
      }
      case "browser_create": {
        if (args.hostId !== ids[index]) throw new Error("Hub 已切换");
        const frame = document.createElement("iframe");
        frame.name = args.id;
        Object.assign(frame.style, { position: "fixed", left: "-2000px", top: "-2000px", width: "800px", height: "600px", zIndex: 20, border: 0, pointerEvents: "none" });
        const entry = { frame, events: args.events, hostId: args.hostId, shown: false };
        views.set(args.id, entry);
        document.body.append(frame);
        state.events.push(["create", entry.hostId, args.id]);
        await navigate(entry, args.url);
        return;
      }
      case "browser_bounds": {
        const entry = activeView(args.id);
        const { frame } = entry;
        entry.shown = !!args.bounds;
        if (!args.bounds) Object.assign(frame.style, { left: "-2000px", top: "-2000px" });
        else {
          const { x, y, width, height } = args.bounds;
          Object.assign(frame.style, { left: x + "px", top: y + "px", width: width + "px", height: height + "px" });
        }
        return;
      }
      case "browser_close": close(args.id); return;
      case "browser_navigate": return navigate(activeView(args.id), args.url);
      case "browser_style": return;
      case "browser_action": {
        const opener = activeView(args.id);
        const response = await fetch("/fixture-action", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ id: args.id, action: args.action }),
        });
        const result = await response.json();
        if (!response.ok) throw new Error(result.error);
        if (activeView(args.id) !== opener) throw new Error("浏览器标签已关闭");
        return result.value;
      }
      case "browser_bookmarks": return { entries: [], source: null };
      case "chrome_status": return { connected: false, port: 0, extensionDir: "", tabs: [] };
      case "updates_get": return { state: "manual", current: "test", reason: "fixture" };
      case "updates_watch": args.events.send({ state: "manual", current: "test", reason: "fixture" }); return;
      case "updates_get_auto_install": return false;
      case "local_hub_status": return { installed: false, running: false };
      case "set_theme": case "updates_activity": case "listen_for_notice": case "notify": case "window_command": return;
      case "list_open_apps": return [];
      default: throw new Error("unexpected desktop fixture IPC " + command);
    }
  }
  window.__TAURI__ = { core: { Channel, invoke } };
}

async function runNativeAction(page, id, action) {
  const { frameTree } = await page.send("Page.getFrameTree");
  const frame = frameTree.childFrames?.find(child => child.frame.name === id)?.frame;
  assert.ok(frame, `native view frame missing: ${id}`);
  const { executionContextId } = await page.send("Page.createIsolatedWorld", {
    frameId: frame.id,
    worldName: "crossagents-browser-action",
  });
  const result = await page.send("Runtime.evaluate", {
    expression: `(${pageScript})(${JSON.stringify(action)})`,
    contextId: executionContextId,
    returnByValue: true,
    awaitPromise: true,
    // In Chromium, a synthetic click from an async IPC call has no transient
    // activation. Give the page operation its gesture inside the opener frame.
    userGesture: action.action === "click",
  });
  if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
  const value = result.result.value;
  if (value?.error) throw new Error(value.error);
  return { value };
}

async function relayNativePopups(page, signal) {
  // Discover real child windows independently of IPC calls. Tauri's native
  // callback is asynchronous too and retains the opener's own event channel.
  const { targetInfo: parent } = await page.send("Target.getTargetInfo");
  const relayed = new Set();
  while (!signal.aborted) {
    const { targetInfos } = await page.send("Target.getTargets");
    const popups = targetInfos.filter(target => target.type === "page" &&
      !relayed.has(target.targetId) && target.openerId === parent.targetId &&
      target.openerFrameId && target.url && target.url !== "about:blank");
    for (const popup of popups) {
      const { frameTree } = await page.send("Page.getFrameTree");
      const opener = frameTree.childFrames?.find(child => child.frame.id === popup.openerFrameId)?.frame;
      const closed = await page.send("Target.closeTarget", { targetId: popup.targetId });
      assert.equal(closed.success, true, "close intercepted Chromium popup");
      relayed.add(popup.targetId);
      if (opener?.name && !signal.aborted) {
        const event = { targetId: popup.targetId, openerFrameId: popup.openerFrameId, url: popup.url };
        await page.evaluate(`browserFixture.nativePopup(${JSON.stringify(opener.name)}, ${JSON.stringify(event)})`);
      }
    }
    await sleep(40);
  }
}

async function createSession(hub, name, plugin) {
  const created = await hubRequest(hub.port, "POST", "/v1/agents", {
    token: hub.token, body: { name, plugin, model: "mock-opus", cwd: hub.home, topic: name },
  });
  assert.equal(created.status, 201, created.text);
  const agent = created.json();
  assert.equal(agent.topic, name);
  const receipt = await hubRequest(hub.port, "POST", `/v1/agents/${agent.id}/messages`, {
    token: hub.token, body: { text: "Start browser test session." },
  });
  assert.equal(receipt.status, 202, receipt.text);
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    const file = join(hub.home, "agent-tokens.json");
    if (existsSync(file)) {
      try {
        const tokens = JSON.parse(readFileSync(file, "utf8"));
        const token = Object.entries(tokens).find(([, identity]) => identity.agent === agent.id)?.[0];
        if (token) return { id: agent.id, topic: agent.topic, hub, token };
      } catch { /* The real Hub is updating its fixture sessions. */ }
    }
    await sleep(50);
  }
  assert.fail(`ACP fixture session did not start: ${name}`);
}

async function browserTool(agent, name, args, error) {
  const reply = await hubRequest(agent.hub.port, "POST", `/v1/me/tools/${name}`, { token: agent.token, body: args, timeoutMs: 35_000 });
  if (error) {
    assert.equal(reply.status, 409, reply.text);
    assert.match(reply.json().error.message, error);
    return;
  }
  assert.equal(reply.status, 200, reply.text);
  return reply.json();
}

export async function verifyBrowserIsolation(binPath = resolveHubBinary()) {
  const mock = resolve(process.env.CROSSAGENTS_MOCK_AGENT || join(dirname(binPath), process.platform === "win32" ? "crossagents-mock-agent.exe" : "crossagents-mock-agent"));
  assert.ok(existsSync(mock), "CI must build crossagents-mock-agent for the real browser request regression");
  const pluginConfig = ["fixture-maya", "fixture-minimax"].map(name =>
    `[plugins.${name}]\ncommand = [${JSON.stringify(mock.replaceAll("\\", "/"))}]\nmodels = ["mock-opus", "mock-haiku"]\n`).join("\n");
  const hubs = [];
  const proxies = [];
  const stopPopups = new AbortController();
  let popupRelay;
  let popupRelayError;
  let server;
  let page;
  try {
    for (let i = 0; i < 2; i++) {
      const hub = await startRealHub(binPath, { pluginConfig });
      hubs.push(hub);
      proxies.push(await startGuiProxyServer(hub.port, hub.token));
    }
    const a = await createSession(hubs[0], "Maya", "fixture-maya");
    const b = await createSession(hubs[0], "MiniMax", "fixture-minimax");
    const c = await createSession(hubs[1], "Other Hub", "fixture-maya");
    const hosts = await Promise.all(hubs.map(async (hub, i) => {
      const info = await hubRequest(hub.port, "GET", "/v1/info", { token: hub.token });
      const id = info.json().hub_id;
      return { id, hubId: id, name: "Isolation-Hub-" + i, rawHost: "Isolation-Hub-" + i, status: "connected", via: "direct", waitingCount: 0, runningCount: 0 };
    }));
    server = await startFixtureServer(proxies, (id, action) => runNativeAction(page, id, action));
    page = await launchCdpBrowser({ width: 1400, height: 900 });
    await page.send("Page.addScriptToEvaluateOnNewDocument", {
      source: `if (window === window.top) { (${desktopFixture.toString()})(${JSON.stringify(hosts)}); }`,
    });
    const route = agent => `#/s/${agent.id}`;
    const tabList = "Array.from(document.querySelectorAll('[data-tab^=web]'), row => row.dataset.tab.slice(4))";
    const selected = "document.querySelector('[data-tab^=web] [aria-selected=true]')?.parentElement.dataset.tab.slice(4)";
    const wait = (expression, label) => waitUntil(page, expression, label, 10_000);
    const conversationReady = agent => {
      const host = hosts[hubs.indexOf(agent.hub)];
      return `browserFixture.streamHost === ${JSON.stringify(host.id)} && location.hash === ${JSON.stringify(route(agent))} && document.querySelector('.ca-chat-head button.ca-chat-title')?.textContent === ${JSON.stringify(agent.topic)} && !!document.querySelector('.ca-chat-head button[aria-label="工具与浏览器"]')`;
    };
    const switchRoute = async (agent) => {
      await page.evaluate(`location.hash = ${JSON.stringify(route(agent))}`);
      await wait(conversationReady(agent), "conversation route");
    };
    const expectTabs = async (tabs) => {
      await wait(`JSON.stringify(${tabList}.sort()) === ${JSON.stringify(JSON.stringify(tabs.slice().sort()))}`, "isolated tab row");
    };
    const expectVisible = async (title) => {
      await wait(`JSON.stringify(browserFixture.visibleViews()) === ${JSON.stringify(JSON.stringify(title ? [title] : []))}`, "isolated native viewport");
    };
    const toolTabs = async (agent) => (await browserTool(agent, "browser_tabs", {})).map(tab => tab.tab).sort();
    const url = name => `${server.url}/fixture/${name}`;

    await page.navigate(server.url + route(a));
    popupRelay = relayNativePopups(page, stopPopups.signal).catch(error => { popupRelayError = error; });
    await wait(conversationReady(a), "real browser SSE and Maya route");
    const aTab = (await browserTool(a, "browser_open", { url: url("a") })).tab;
    await expectTabs([aTab]);
    await expectVisible("a");

    // A background browser_open must not replace Maya's foreground tab.
    const bTab = (await browserTool(b, "browser_open", { url: url("b") })).tab;
    await expectTabs([aTab]);
    assert.equal(await page.evaluate(selected), aTab);
    await expectVisible("a");
    assert.deepEqual(await toolTabs(a), [aTab]);
    assert.deepEqual(await toolTabs(b), [bTab]);
    await browserTool(b, "browser_snapshot", { tab: aTab }, /另一个对话/);
    await browserTool(b, "browser_close", { tab: aTab }, /另一个对话/);

    await switchRoute(b);
    await expectTabs([bTab]);
    await expectVisible("b");
    // Real DOM popup from A's hidden page must stay with A.
    const snapshot = await browserTool(a, "browser_snapshot", { tab: aTab });
    const ref = Number(snapshot.text.match(/\[ref=(\d+)\].*Open popup/)[1]);
    await browserTool(a, "browser_click", { tab: aTab, ref });
    await wait("browserFixture.events.some(e => e[0] === 'popup' && e[2] === 'a')", "actual popup from background opener");
    const popupEvents = await page.evaluate("browserFixture.events.filter(e => e[0] === 'popup')");
    assert.equal(popupEvents.length, 1);
    assert.equal(popupEvents[0][1], hosts[0].id);
    assert.equal(popupEvents[0][3].url, url("popup-a"));
    assert.ok(popupEvents[0][3].targetId && popupEvents[0][3].openerFrameId);
    let aTabs;
    const untilPopup = Date.now() + 10_000;
    do { aTabs = await toolTabs(a); if (aTabs.length === 2) break; await sleep(50); } while (Date.now() < untilPopup);
    assert.equal(aTabs.length, 2, "popup belongs to opener's agent");
    const popup = aTabs.find(tab => tab !== aTab);
    const popupSnapshot = await browserTool(a, "browser_snapshot", { tab: popup });
    assert.match(popupSnapshot.text, /popup-a/);
    assert.deepEqual(await toolTabs(b), [bTab]);
    await browserTool(b, "browser_snapshot", { tab: popup }, /另一个对话/);
    const savedPopup = host => page.evaluate(`JSON.parse(localStorage.getItem(${JSON.stringify("crossagents.panes@" + host.id)}))?.web[${JSON.stringify("web:" + popup)}] ?? null`);
    assert.deepEqual(await savedPopup(hosts[0]), { url: url("popup-a"), owner: a.id });
    assert.equal(await savedPopup(hosts[1]), null);
    await expectTabs([bTab]);
    await expectVisible("b");

    // Human takeover still refuses the agent; the human can close the same tab with X.
    await browserTool(b, "browser_snapshot", { tab: bTab });
    await wait("Array.from(document.querySelectorAll('button')).some(b => b.textContent.trim() === '接管')", "agent hold shown");
    await page.evaluate("Array.from(document.querySelectorAll('button')).find(b => b.textContent.trim() === '接管').click()");
    await browserTool(b, "browser_close", { tab: bTab }, /human_control:/);
    // Human X closes B on the same path; no persisted entry and no native window.
    await page.evaluate(`document.querySelector('[data-tab="web:${bTab}"] button[title^="关闭"]').click()`);
    await expectTabs([]);
    await expectVisible(null);
    assert.deepEqual(await toolTabs(b), []);
    await switchRoute(a);
    await expectTabs([aTab, popup]);
    await browserTool(a, "browser_close", { tab: popup });
    await expectTabs([aTab]);
    await page.navigate(server.url + "/?reload=1" + route(a));
    await wait(conversationReady(a), "real browser SSE and Maya route after reload");
    await expectTabs([aTab]);
    await expectVisible("a");
    assert.deepEqual(await toolTabs(a), [aTab]);

    // Switch to a second real Hub, then restore A without reviving either closed tab.
    await page.evaluate("document.querySelector('nav[aria-label=\"Hub 栏\"] button[aria-label^=\"Isolation-Hub-1\"]').click()");
    await wait(`browserFixture.streamHost === ${JSON.stringify(hosts[1].id)}`, "new Hub's real SSE");
    await switchRoute(c);
    const cTab = (await browserTool(c, "browser_open", { url: url("c") })).tab;
    await expectTabs([cTab]);
    await expectVisible("c");
    assert.deepEqual(await toolTabs(c), [cTab]);
    await browserTool(c, "browser_close", { tab: aTab }, /已有的 tab/);
    await browserTool(c, "browser_close", { tab: popup }, /已有的 tab/);
    await page.evaluate("document.querySelector('nav[aria-label=\"Hub 栏\"] button[aria-label^=\"Isolation-Hub-0\"]').click()");
    await wait(`browserFixture.streamHost === ${JSON.stringify(hosts[0].id)}`, "original Hub's real SSE restored");
    await switchRoute(a);
    await expectTabs([aTab]);
    await expectVisible("a");
    assert.deepEqual(await toolTabs(a), [aTab]);
    assert.deepEqual(await toolTabs(b), []);

    // Archive runs the same close and persistence transition.
    const archived = await hubRequest(a.hub.port, "POST", `/v1/agents/${a.id}/archive`, { token: a.hub.token, body: { archived: true } });
    assert.equal(archived.status, 200, archived.text);
    await wait("browserFixture.liveViews().length === 0", "archive disposed the native page");
    const saved = await page.evaluate(`JSON.parse(localStorage.getItem(${JSON.stringify("crossagents.panes@" + hosts[0].id)}))`);
    assert.equal(saved.web["web:" + aTab], undefined);
    assert.equal(saved.web["web:" + bTab], undefined);
    assert.equal(saved.web["web:" + popup], undefined);
    assert.ok(!saved.right.tabs.includes("web:" + aTab) && !saved.bottom.tabs.includes("web:" + aTab));
    console.log("[PASS] Browser isolation — real Hub and ACP sessions, opener popup, both close paths, reload, archive and Hub switching");
  } finally {
    stopPopups.abort();
    await popupRelay;
    await page?.close();
    await server?.close();
    for (const proxy of proxies) await proxy.close();
    for (const hub of hubs) await hub.stop();
    if (popupRelayError) throw popupRelayError;
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === resolve(process.argv[1])) {
  ensureBuiltBundle("gui");
  await verifyBrowserIsolation();
}
