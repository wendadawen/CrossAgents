import type { PairingRecord } from "../types.ts";
import {
  detectClientOs,
  TransportError,
  type EventHandle,
  type HttpMethod,
  type HttpReply,
  type HubTransport,
} from "../transportContract.ts";

export type SseFrame = {
  id?: string;
  data: string;
};

/**
 * Incremental SSE parser splitting on `\n\n` frames (handling `\r\n` / `\r` across chunk
 * boundaries), concatenating multi-line `data:` fields, and tracking `id:` lines.
 */
export function createSseParser() {
  let buffer = "";
  let pendingCr = false;
  let lastEventId: string | undefined;

  const parseBlock = (block: string): SseFrame | null => {
    const dataLines: string[] = [];
    for (const line of block.split("\n")) {
      if (!line || line.startsWith(":")) continue;
      const colon = line.indexOf(":");
      const field = colon < 0 ? line : line.slice(0, colon);
      const rawVal = colon < 0 ? "" : line.slice(colon + 1);
      const value = rawVal.startsWith(" ") ? rawVal.slice(1) : rawVal;
      if (field === "id") {
        if (!value.includes("\0")) lastEventId = value;
      } else if (field === "data") {
        dataLines.push(value);
      }
    }
    if (dataLines.length === 0) return null;
    return { ...(lastEventId !== undefined ? { id: lastEventId } : {}), data: dataLines.join("\n") };
  };

  return {
    push(chunk: string): SseFrame[] {
      let text = chunk;
      if (pendingCr) {
        pendingCr = false;
        if (text.startsWith("\n")) {
          text = text.slice(1);
          buffer += "\n";
        } else {
          buffer += "\n";
        }
      }
      if (text.endsWith("\r")) {
        pendingCr = true;
        text = text.slice(0, -1);
      }
      buffer += text.replace(/\r\n?/g, "\n");
      const frames: SseFrame[] = [];
      let end: number;
      while ((end = buffer.indexOf("\n\n")) >= 0) {
        const block = buffer.slice(0, end);
        buffer = buffer.slice(end + 2);
        const frame = parseBlock(block);
        if (frame) frames.push(frame);
      }
      return frames;
    },
    getLastEventId(): string | undefined {
      return lastEventId;
    },
  };
}

export class DirectHttpTransport implements HubTransport {
  readonly mode = "direct" as const;
  private baseUrl: string;
  private token: string;
  private closed = false;
  private controllers = new Set<AbortController>();

  constructor(record: PairingRecord) {
    if (!record.baseUrl) {
      throw new TransportError("bad_config", "缺少 HTTPS 直连地址");
    }
    this.baseUrl = record.baseUrl.replace(/\/+$/, "");
    this.token = record.token;
  }

  private openRequest(): AbortController {
    if (this.closed) throw new TransportError("disconnected", "连接已断开");
    const controller = new AbortController();
    this.controllers.add(controller);
    return controller;
  }

  async request(method: HttpMethod, path: string, body?: unknown): Promise<HttpReply> {
    const controller = this.openRequest();
    try {
      const res = await fetch(`${this.baseUrl}${path}`, {
        method,
        headers: {
          Authorization: `Bearer ${this.token}`,
          "x-crossagents-client-os": detectClientOs(),
          ...(body === undefined ? {} : { "Content-Type": "application/json" }),
        },
        body: body === undefined ? undefined : JSON.stringify(body),
        signal: controller.signal,
        cache: "no-store",
      });
      if (res.status === 401) throw new TransportError("unauthorized", "客户端授权已失效或被 Hub 吊销", 401);
      return { status: res.status, body: await res.text() };
    } catch (err) {
      if (err instanceof TransportError) throw err;
      throw new TransportError("hub_offline", `无法访问 Hub 地址：${err instanceof Error ? err.message : String(err)}`);
    } finally {
      this.controllers.delete(controller);
    }
  }

  async subscribeEvents(
    since: number | undefined,
    onEvent: (rawJson: string) => void,
    onError: (err: TransportError) => void,
  ): Promise<EventHandle> {
    const controller = this.openRequest();
    const resumeId = since !== undefined ? String(since) : undefined;
    const query = resumeId ? `since=${encodeURIComponent(resumeId)}` : "live=true";
    let res: Response;
    try {
      res = await fetch(`${this.baseUrl}/v1/events?${query}`, {
        headers: {
          Authorization: `Bearer ${this.token}`,
          "x-crossagents-client-os": detectClientOs(),
          Accept: "text/event-stream",
          ...(resumeId ? { "Last-Event-ID": resumeId } : {}),
        },
        signal: controller.signal,
        cache: "no-store",
      });
      if (res.status === 401) throw new TransportError("unauthorized", "客户端授权已失效或被 Hub 吊销", 401);
      if (res.status !== 200 || !res.body || res.headers.get("content-type")?.split(";")[0].trim().toLowerCase() !== "text/event-stream") {
        throw new TransportError("http", `事件流 HTTP ${res.status}`, res.status);
      }
    } catch (err) {
      controller.abort();
      this.controllers.delete(controller);
      if (err instanceof TransportError) throw err;
      throw new TransportError("hub_offline", err instanceof Error ? err.message : String(err));
    }

    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    const parser = createSseParser();
    void (async () => {
      try {
        while (!controller.signal.aborted) {
          const { done, value } = await reader.read();
          if (done) break;
          for (const frame of parser.push(decoder.decode(value, { stream: true }))) {
            if (!controller.signal.aborted) onEvent(frame.data);
          }
        }
        if (!controller.signal.aborted) {
          for (const frame of parser.push(decoder.decode())) onEvent(frame.data);
          onError(new TransportError("transport", "事件流已断开"));
        }
      } catch (err) {
        if (!controller.signal.aborted) onError(new TransportError("hub_offline", err instanceof Error ? err.message : String(err)));
      } finally {
        this.controllers.delete(controller);
        reader.releaseLock();
      }
    })();

    return { cancel: () => controller.abort() };
  }

  isClosed(): boolean {
    return this.closed;
  }

  async close(): Promise<void> {
    this.closed = true;
    for (const controller of this.controllers) controller.abort();
    this.controllers.clear();
  }
}
