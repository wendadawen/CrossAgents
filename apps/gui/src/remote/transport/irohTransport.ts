import { isTauriAndroid, nativeDecodeInvite, nativeRedeemInvite } from "../nativeBridge";
import type { InvitePreview, PairingRecord } from "../types";
import { sanitizeRelayUrlJs } from "./diagnostics";
import {
  detectClientOs,
  TransportError,
  type EventHandle,
  type HttpMethod,
  type HttpReply,
  type HubTransport,
} from "../transportContract";
import { loadWasm, parseWasmError, type WasmLinkSessionInstance } from "./wasmLoader";

export async function decodeInviteLocal(code: string): Promise<InvitePreview> {
  const trimmed = code.trim();
  if (!trimmed) return { ok: false, error: "请输入或扫描配对码" };
  if (isTauriAndroid()) {
    return nativeDecodeInvite(trimmed);
  }
  try {
    const mod = await loadWasm();
    return JSON.parse(mod.decode_invite(trimmed)) as InvitePreview;
  } catch {
    const cleaned = trimmed.replace(/\s+/g, "");
    if (!cleaned.startsWith("ca1-")) {
      return { ok: false, error: "不是有效的 CrossAgents 配对码（应以 ca1- 开头）" };
    }
    try {
      const b64 = cleaned.slice(4).replace(/-/g, "+").replace(/_/g, "/");
      const pad = b64.length % 4 === 0 ? "" : "=".repeat(4 - (b64.length % 4));
      const json = JSON.parse(atob(b64 + pad)) as {
        e?: string;
        r?: string;
        c?: boolean;
        a?: string[];
        h?: string;
        x?: number;
      };
      if (!json.e || !json.x) return { ok: false, error: "配对码结构不完整" };
      return {
        ok: true,
        host: json.h || "CrossAgents Hub",
        expires: json.x,
        has_relay: Boolean(json.r),
        relay: json.r ? sanitizeRelayUrlJs(json.r) : null,
        custom_relay: Boolean(json.c),
        lan_addrs: json.a?.length ?? 0,
      };
    } catch {
      return { ok: false, error: "配对码内容损坏" };
    }
  }
}

export async function redeemInviteWasm(code: string, deviceName: string): Promise<PairingRecord> {
  const os = detectClientOs();
  if (isTauriAndroid()) {
    return nativeRedeemInvite(code, deviceName, os);
  }
  const mod = await loadWasm();
  const raw = await mod.redeem_invite(code.trim(), deviceName.trim() || "我的设备", os);
  const parsed = JSON.parse(raw) as {
    ok: boolean;
    error?: string;
    paired?: {
      device: { id: string; name: string; level?: string };
      token: string;
      host: string;
      endpoint: string;
      relay?: string | null;
      custom_relay?: boolean;
      addrs?: string[];
    };
  };
  if (!parsed.ok || !parsed.paired) {
    throw new TransportError("transport", parsed.error || "配对失败，请重试");
  }
  const p = parsed.paired;
  return {
    mode: "iroh",
    endpoint: p.endpoint,
    relay: p.relay ?? null,
    customRelay: Boolean(p.custom_relay),
    addrs: p.addrs ?? [],
    host: p.host || "CrossAgents Hub",
    deviceId: p.device.id,
    deviceName: p.device.name,
    token: p.token,
    level: p.device.level,
    pairedAt: new Date().toISOString(),
  };
}

export class IrohWasmTransport implements HubTransport {
  readonly mode = "iroh" as const;
  readonly connectedRelay: string;
  private session: WasmLinkSessionInstance;

  private constructor(session: WasmLinkSessionInstance) {
    this.session = session;
    this.connectedRelay = session.connected_relay();
  }

  static async connect(
    record: PairingRecord,
    onStage?: (detail: string) => void,
  ): Promise<IrohWasmTransport> {
    if (!record.endpoint) {
      throw new TransportError("bad_config", "缺少 Hub 公钥配置");
    }
    const mod = await loadWasm(onStage);
    onStage?.("正在经中继连接 Hub…");
    const cfg = JSON.stringify({
      endpoint: record.endpoint,
      relay: record.relay ?? null,
      custom_relay: Boolean(record.customRelay),
      token: record.token,
      os: detectClientOs(),
    });
    try {
      const session = await mod.WasmLinkSession.connect(cfg);
      return new IrohWasmTransport(session);
    } catch (err) {
      throw parseWasmError(err);
    }
  }

  async request(method: HttpMethod, path: string, body?: unknown): Promise<HttpReply> {
    try {
      const jsonBody = body === undefined ? undefined : JSON.stringify(body);
      const raw = await this.session.request(method, path, jsonBody);
      return JSON.parse(raw) as HttpReply;
    } catch (err) {
      throw parseWasmError(err);
    }
  }

  async subscribeEvents(
    since: number | undefined,
    onEvent: (rawJson: string) => void,
    onError: (err: TransportError) => void,
  ): Promise<EventHandle> {
    try {
      const sub = await this.session.subscribe_events(
        since,
        onEvent,
        (errJson) => onError(parseWasmError(errJson)),
      );
      return {
        cancel: () => {
          try {
            sub.cancel();
          } catch {
            // ignore double-cancel
          }
        },
      };
    } catch (err) {
      throw parseWasmError(err);
    }
  }

  isClosed(): boolean {
    try {
      return this.session.is_closed();
    } catch {
      return true;
    }
  }

  async close(): Promise<void> {
    try {
      await this.session.close();
    } catch {
      // ignore close errors
    }
  }
}
