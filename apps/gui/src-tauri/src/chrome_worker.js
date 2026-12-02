const attached = new Set();
const openedByAgent = new Set();
const logs = new Map();
const internalPorts = new Set([7422, 1420]);
let polling = false;

try {
  const bridgePort = Number(new URL(BRIDGE).port);
  if (bridgePort > 0) internalPorts.add(bridgePort);
} catch {}

function updateInternalPorts(ports) {
  if (!Array.isArray(ports)) return;
  internalPorts.clear();
  internalPorts.add(7422);
  internalPorts.add(1420);
  try {
    const bridgePort = Number(new URL(BRIDGE).port);
    if (bridgePort > 0) internalPorts.add(bridgePort);
  } catch {}
  for (const p of ports) {
    const n = Number(p);
    if (Number.isInteger(n) && n > 0 && n <= 65535) internalPorts.add(n);
  }
}

function isLoopbackOrUnspecifiedHost(host) {
  const bare = host.startsWith("[") && host.endsWith("]") ? host.slice(1, -1) : host;
  return (
    bare === "localhost" ||
    bare === "0.0.0.0" ||
    bare === "::1" ||
    bare === "::" ||
    /^127\./.test(bare) ||
    /^::ffff:(?:127\.|0\.0\.0\.0|7f[0-9a-f]{2}:|0:0)/i.test(bare)
  );
}

function assertAllowedUrl(rawUrl) {
  let parsed;
  try {
    parsed = new URL(rawUrl || "");
  } catch {
    throw new Error("仅可操作 HTTP 或 HTTPS 页面");
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw new Error("仅可操作 HTTP 或 HTTPS 页面");
  }
  if (parsed.username || parsed.password) {
    throw new Error("禁止访问包含凭据的页面地址");
  }
  const host = parsed.hostname.toLowerCase().replace(/\.+$/, "");
  if (host === "tauri.localhost" || host === "ipc.localhost" || host === "crossagents-preview.localhost") {
    throw new Error("禁止访问内部或受保护的本地地址");
  }
  const port = Number(parsed.port || (parsed.protocol === "https:" ? 443 : 80));
  if (internalPorts.has(port) && isLoopbackOrUnspecifiedHost(host)) {
    throw new Error("禁止访问内部或受保护的本地地址");
  }
}

function pushLog(tabId, level, text, ts) {
  const entries = logs.get(tabId) ?? [];
  entries.push({ level: String(level ?? "log"), text: String(text ?? "").slice(0, 1000), ts: Number(ts) || Date.now() });
  if (entries.length > 150) entries.shift();
  logs.set(tabId, entries);
}

function waitTabComplete(tabId, timeoutMs = 12000) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      chrome.tabs.onUpdated.removeListener(onUpdated);
      chrome.tabs.onRemoved.removeListener(onRemoved);
      resolve();
    };
    const onUpdated = (id, info) => {
      if (id === tabId && info.status === "complete") finish();
    };
    const onRemoved = (id) => {
      if (id === tabId) finish();
    };
    const timer = setTimeout(finish, timeoutMs);
    chrome.tabs.onUpdated.addListener(onUpdated);
    chrome.tabs.onRemoved.addListener(onRemoved);
    chrome.tabs.get(tabId).then((tab) => {
      if (tab?.status === "complete") finish();
    }).catch(finish);
  });
}

async function execute(command) {
  const tabId = command.tabId;
  switch (command.kind) {
    case "open": {
      assertAllowedUrl(command.url);
      const tab = tabId
        ? await chrome.tabs.update(tabId, { url: command.url, active: true })
        : await chrome.tabs.create({ url: command.url, active: true });
      if (!tabId && tab?.id) openedByAgent.add(tab.id);
      if (tab?.id) await waitTabComplete(tab.id, 12000);
      const latest = tab?.id ? await chrome.tabs.get(tab.id).catch(() => tab) : tab;
      assertAllowedUrl(latest.url || command.url);
      return {
        tab: `chrome:${latest.id}`,
        url: latest.url || command.url,
        title: latest.title || latest.url || command.url,
      };
    }
    case "activate": {
      const tab = await chrome.tabs.update(tabId, { active: true });
      await chrome.windows.update(tab.windowId, { focused: true });
      return { ok: true };
    }
    case "close": {
      if (!openedByAgent.has(tabId)) {
        throw new Error("不能关闭非 Agent 打开的外部 Chrome 标签页，避免误关用户的页面");
      }
      await chrome.tabs.remove(tabId);
      openedByAgent.delete(tabId);
      return { ok: true };
    }
    case "navigate":
      if (command.action === "reload") await chrome.tabs.reload(tabId);
      else if (command.action === "back") await chrome.tabs.goBack(tabId);
      else if (command.action === "forward") await chrome.tabs.goForward(tabId);
      else throw new Error("未知的导航操作");
      await waitTabComplete(tabId, 10000);
      return { ok: true };
    case "evaluate":
    case "console":
    case "screenshot": {
      const tab = await chrome.tabs.get(tabId);
      try {
        assertAllowedUrl(tab.url);
      } catch (err) {
        if (attached.has(tabId)) {
          attached.delete(tabId);
          logs.delete(tabId);
          await chrome.debugger.detach({ tabId }).catch(() => {});
        }
        throw err;
      }
      if (!attached.has(tabId)) {
        await chrome.debugger.attach({ tabId }, "1.3");
        attached.add(tabId);
        await chrome.debugger.sendCommand({ tabId }, "Runtime.enable");
      }
      if (command.kind === "console") return logs.get(tabId) ?? [];
      if (command.kind === "screenshot") {
        const image = await chrome.debugger.sendCommand({ tabId }, "Page.captureScreenshot", { format: "png" });
        return { image_base64: image.data, mime: "image/png" };
      }
      const response = await chrome.debugger.sendCommand({ tabId }, "Runtime.evaluate", {
        expression: command.expression, returnByValue: true,
      });
      if (response.exceptionDetails) {
        const detail = response.exceptionDetails.exception?.description || response.exceptionDetails.text || "Chrome 未能执行页面操作";
        throw new Error(detail);
      }
      if (response.result?.value?.error) throw new Error(response.result.value.error);
      return response.result?.value;
    }
    default:
      throw new Error("未知的浏览器操作");
  }
}

async function api(path, body) {
  const response = await fetch(BRIDGE + path, {
    method: "POST",
    headers: { "Content-Type": "application/json", Authorization: "Bearer " + BRIDGE_KEY },
    body: JSON.stringify(body),
  });
  if (!response.ok) throw new Error("CrossAgents 桥接不可用");
  return response.json();
}

async function poll() {
  if (polling) return;
  polling = true;
  while (true) {
    try {
      const tabs = await chrome.tabs.query({});
      const response = await api("/poll", { tabs: tabs.map(({ id, url, title, active }) => ({ id, url, title, active })) });
      updateInternalPorts(response.internalPorts);
      for (const command of response.commands) {
        let reply;
        try { reply = { id: command.id, value: await execute(command), ok: true }; }
        catch (error) { reply = { id: command.id, error: error instanceof Error ? error.message : String(error), ok: false }; }
        await api("/reply", reply);
      }
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 2500));
    }
  }
}

chrome.debugger.onEvent.addListener(({ tabId }, method, params) => {
  if (!attached.has(tabId)) return;
  if (method === "Runtime.consoleAPICalled") {
    const text = (params.args ?? []).map(({ value, description }) => String(value ?? description ?? "")).join(" ");
    pushLog(tabId, params.type ?? "log", text, params.timestamp);
  } else if (method === "Runtime.exceptionThrown") {
    const details = params.exceptionDetails || {};
    const text = details.exception?.description || details.text || "Uncaught exception";
    pushLog(tabId, "error", text, params.timestamp);
  }
});
chrome.debugger.onDetach.addListener(({ tabId }) => {
  attached.delete(tabId);
  logs.delete(tabId);
});
chrome.tabs.onRemoved.addListener((tabId) => {
  openedByAgent.delete(tabId);
  attached.delete(tabId);
  logs.delete(tabId);
});
chrome.alarms.create("crossagents-keepalive", { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener(() => void poll());
void poll();
