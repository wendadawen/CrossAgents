import type { PairingRecord } from "../types";
import {
  detectClientOs,
  TransportError,
  type EventHandle,
  type HttpMethod,
  type HttpReply,
  type HubTransport,
} from "../transportContract";

export class DirectHttpTransport implements HubTransport {
  readonly mode = "direct" as const;
  private baseUrl: string;
  private token: string;
  private closed = false;

  constructor(record: PairingRecord) {
    if (!record.baseUrl) {
      throw new TransportError("bad_config", "缺少 HTTPS 直连地址");
    }
    this.baseUrl = record.baseUrl.replace(/\/+$/, "");
    this.token = record.token;
  }

  async request(method: HttpMethod, path: string, body?: unknown): Promise<HttpReply> {
    let res: Response;
    try {
      res = await fetch(`${this.baseUrl}${path}`, {
        method,
        headers: {
          Authorization: `Bearer ${this.token}`,
          "x-crossagents-client-os": detectClientOs(),
          ...(body === undefined ? {} : { "Content-Type": "application/json" }),
        },
        body: body === undefined ? undefined : JSON.stringify(body),
      });
    } catch (err) {
      throw new TransportError("hub_offline", `无法访问主机地址：${err instanceof Error ? err.message : String(err)}`);
    }
    const text = await res.text();
    if (res.status === 401) {
      throw new TransportError("unauthorized", "设备授权已失效或被主机吊销", 401);
    }
    return { status: res.status, body: text };
  }

  async subscribeEvents(
    since: number | undefined,
    onEvent: (rawJson: string) => void,
    onError: (err: TransportError) => void,
  ): Promise<EventHandle> {
    const controller = new AbortController();
    const query = since && since > 0 ? `since=${since}` : "live=true";

    (async () => {
      try {
        const res = await fetch(`${this.baseUrl}/v1/events?${query}`, {
          headers: {
            Authorization: `Bearer ${this.token}`,
            "x-crossagents-client-os": detectClientOs(),
            Accept: "text/event-stream",
          },
          signal: controller.signal,
        });
        if (res.status === 401) {
          onError(new TransportError("unauthorized", "设备授权已失效或被主机吊销", 401));
          return;
        }
        if (!res.ok || !res.body) {
          onError(new TransportError("http", `事件流 HTTP ${res.status}`, res.status));
          return;
        }
        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          let nl = buffer.indexOf("\n");
          while (nl !== -1) {
            const line = buffer.slice(0, nl).replace(/\r$/, "");
            buffer = buffer.slice(nl + 1);
            if (line.startsWith("data:")) {
              const payload = line.slice(5).trimStart();
              if (payload) onEvent(payload);
            }
            nl = buffer.indexOf("\n");
          }
        }
        if (!controller.signal.aborted) {
          onError(new TransportError("transport", "事件流已断开"));
        }
      } catch (err) {
        if (!controller.signal.aborted) {
          onError(new TransportError("hub_offline", err instanceof Error ? err.message : String(err)));
        }
      }
    })();

    return {
      cancel: () => controller.abort(),
    };
  }

  isClosed(): boolean {
    return this.closed;
  }

  async close(): Promise<void> {
    this.closed = true;
  }
}
