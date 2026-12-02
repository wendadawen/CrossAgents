import type { RelayDiagItem } from "../transportContract";

const DEFAULT_N0_RELAYS = [
  "https://usw1-1.relay.n0.iroh.link/",
  "https://aps1-1.relay.n0.iroh.link/",
  "https://euc1-1.relay.n0.iroh.link/",
];

export function sanitizeRelayUrlJs(raw: string): string {
  try {
    const u = new URL(raw.trim());
    if (u.hostname.endsWith(".")) {
      u.hostname = u.hostname.replace(/\.+$/, "");
    }
    if (!u.pathname.endsWith("/")) {
      u.pathname = `${u.pathname}/`;
    }
    return u.toString();
  } catch {
    return raw.trim();
  }
}

export async function runRelayDiagnostics(preferredRelay?: string | null): Promise<RelayDiagItem[]> {
  const urls: string[] = [];
  if (preferredRelay && preferredRelay.trim()) {
    urls.push(sanitizeRelayUrlJs(preferredRelay));
  }
  for (const fallback of DEFAULT_N0_RELAYS) {
    if (!urls.includes(fallback)) urls.push(fallback);
  }

  async function probeOne(relayUrl: string): Promise<RelayDiagItem> {
    let host = relayUrl;
    try {
      host = new URL(relayUrl).host;
    } catch {
      // ignore
    }

    let httpOk = false;
    let httpMs = 0;
    let httpDetail = "";
    const httpStart = performance.now();
    try {
      const ctrl = new AbortController();
      const timer = window.setTimeout(() => ctrl.abort(), 6000);
      const res = await fetch(new URL("ping", relayUrl).toString(), { signal: ctrl.signal });
      window.clearTimeout(timer);
      httpMs = Math.round(performance.now() - httpStart);
      httpOk = res.ok;
      httpDetail = `HTTP ${res.status}`;
    } catch (err) {
      httpMs = Math.round(performance.now() - httpStart);
      httpDetail = err instanceof Error ? err.message : String(err);
    }

    const wsStart = performance.now();
    const wsRes = await new Promise<{ ok: boolean; detail: string }>((resolve) => {
      let settled = false;
      const done = (ok: boolean, detail: string) => {
        if (settled) return;
        settled = true;
        window.clearTimeout(timer);
        resolve({ ok, detail });
      };
      let ws: WebSocket;
      try {
        const wsUrl = new URL("relay", relayUrl);
        wsUrl.protocol = wsUrl.protocol === "http:" ? "ws:" : "wss:";
        ws = new WebSocket(wsUrl.toString(), ["iroh-relay-v2", "iroh-relay-v1"]);
      } catch (err) {
        done(false, err instanceof Error ? err.message : String(err));
        return;
      }
      const timer = window.setTimeout(() => {
        try {
          ws.close();
        } catch {
          // ignore
        }
        done(false, "WebSocket 6s 超时");
      }, 6000);
      ws.onopen = () => {
        const proto = ws.protocol || "(无子协议)";
        try {
          ws.close(1000, "diag");
        } catch {
          // ignore
        }
        done(true, proto);
      };
      ws.onerror = () => {
        // Wait for onclose
      };
      ws.onclose = (ev) => {
        done(false, `关闭 code=${ev.code}${ev.reason ? ` (${ev.reason})` : ""}`);
      };
    });
    const wsMs = Math.round(performance.now() - wsStart);

    return {
      url: relayUrl,
      host,
      httpOk,
      httpMs,
      httpDetail,
      wsOk: wsRes.ok,
      wsMs,
      wsDetail: wsRes.detail,
    };
  }

  return Promise.all(urls.map(probeOne));
}
