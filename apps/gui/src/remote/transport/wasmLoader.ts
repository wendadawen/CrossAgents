import * as wasmBindings from "@crossagents/link-wasm/crossagents_link_wasm.js";
import wasmAssetUrl from "@crossagents/link-wasm/crossagents_link_wasm_bg.wasm?url";
import { TransportError } from "../transportContract";

const WASM_CACHE_NAME = "crossagents-mobile-assets-v1";
const WASM_CHUNK_CACHE_NAME = "crossagents-mobile-chunks-v1";
const CHUNK_STALL_TIMEOUT_MS = 12_000;
const SINGLE_STALL_TIMEOUT_MS = 18_000;

interface WasmChunkManifest {
  file: string;
  totalBytes: number;
  chunkBytes: number;
  chunks: Array<{ file: string; bytes: number }>;
}

export interface WasmLinkModule {
  default: (moduleOrPath?: unknown) => Promise<unknown>;
  decode_invite(code: string): string;
  redeem_invite(code: string, deviceName: string, os: string): Promise<string>;
  WasmLinkSession: {
    connect(configJson: string): Promise<WasmLinkSessionInstance>;
  };
}

export interface WasmLinkSessionInstance {
  connected_relay(): string;
  request(method: string, path: string, body?: string): Promise<string>;
  subscribe_events(
    since: number | undefined,
    onEvent: (json: string) => void,
    onError: (errJson: string) => void,
  ): Promise<{ cancel(): void }>;
  is_closed(): boolean;
  close(): Promise<void>;
}

let wasmPromise: Promise<WasmLinkModule> | null = null;
let wasmReady = false;
const wasmStageListeners = new Set<(detail: string) => void>();

function notifyWasmStage(detail: string) {
  for (const cb of wasmStageListeners) {
    try {
      cb(detail);
    } catch {
      // ignore
    }
  }
}

async function fetchBytesWithStallWatchdog(
  url: string,
  cacheMode: RequestCache,
  stallMs: number,
  onProgress?: (received: number, exactTotal: number) => void,
): Promise<Uint8Array> {
  const ctrl = new AbortController();
  let timer = window.setTimeout(() => ctrl.abort(new Error("下载超时停滞")), stallMs);
  const bump = () => {
    window.clearTimeout(timer);
    timer = window.setTimeout(() => ctrl.abort(new Error("下载中途卡顿超时")), stallMs);
  };

  try {
    const res = await fetch(url, { cache: cacheMode, signal: ctrl.signal });
    if (!res.ok) {
      throw new Error(`HTTP ${res.status} ${res.statusText}`);
    }
    bump();

    if (res.body && typeof res.body.getReader === "function") {
      const reader = res.body.getReader();
      const chunks: Uint8Array[] = [];
      let received = 0;
      const contentEncoding = res.headers.get("content-encoding");
      const clHeader = Number(res.headers.get("content-length") || "0");
      const exactTotal = !contentEncoding && clHeader > 0 ? clHeader : 0;
      let lastUi = 0;
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        if (value && value.byteLength > 0) {
          bump();
          chunks.push(value);
          received += value.byteLength;
          if (onProgress) {
            const now = performance.now();
            if (now - lastUi >= 250) {
              lastUi = now;
              onProgress(received, exactTotal);
            }
          }
        }
      }
      const out = new Uint8Array(received);
      let offset = 0;
      for (const chunk of chunks) {
        out.set(chunk, offset);
        offset += chunk.byteLength;
      }
      return out;
    }

    return new Uint8Array(await res.arrayBuffer());
  } finally {
    window.clearTimeout(timer);
  }
}

async function fetchChunkManifest(absWasmUrl: string): Promise<WasmChunkManifest | null> {
  const manifestUrl = `${absWasmUrl}.json`;
  for (let attempt = 1; attempt <= 2; attempt++) {
    const ctrl = new AbortController();
    const timer = window.setTimeout(() => ctrl.abort(), 8000);
    try {
      const res = await fetch(manifestUrl, {
        cache: attempt === 1 ? "default" : "no-store",
        signal: ctrl.signal,
      });
      if (res.status === 404) return null;
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const parsed = (await res.json()) as WasmChunkManifest;
      if (parsed && Array.isArray(parsed.chunks) && parsed.chunks.length > 0 && parsed.totalBytes > 100_000) {
        return parsed;
      }
      return null;
    } catch {
      if (attempt < 2) await new Promise((r) => window.setTimeout(r, 500));
    } finally {
      window.clearTimeout(timer);
    }
  }
  return null;
}

async function fetchWasmChunked(
  absWasmUrl: string,
  manifest: WasmChunkManifest,
): Promise<Uint8Array> {
  const totalChunks = manifest.chunks.length;
  const results: Array<Uint8Array | null> = new Array(totalChunks).fill(null);
  const chunkUrls = manifest.chunks.map((c) => new URL(c.file, absWasmUrl).toString());

  let chunkCache: Cache | null = null;
  if ("caches" in window) {
    try {
      chunkCache = await caches.open(WASM_CHUNK_CACHE_NAME);
      const validSet = new Set(chunkUrls);
      const existingKeys = await chunkCache.keys();
      await Promise.all(
        existingKeys.filter((k) => !validSet.has(k.url)).map((k) => chunkCache!.delete(k)),
      );
    } catch {
      chunkCache = null;
    }
  }

  let completedCount = 0;
  let completedBytes = 0;

  if (chunkCache) {
    for (let i = 0; i < totalChunks; i++) {
      try {
        const hit = await chunkCache.match(chunkUrls[i]);
        if (hit && hit.ok) {
          const buf = new Uint8Array(await hit.arrayBuffer());
          if (buf.byteLength === manifest.chunks[i].bytes) {
            results[i] = buf;
            completedCount++;
            completedBytes += buf.byteLength;
          }
        }
      } catch {
        // ignore bad cache entry
      }
    }
  }

  const reportProgress = (note?: string) => {
    const pct = Math.min(99, Math.round((completedBytes / manifest.totalBytes) * 100));
    notifyWasmStage(
      note
        ? `正在下载加密内核 ${pct}%（${completedCount}/${totalChunks}，${note}）…`
        : `正在下载加密内核 ${pct}%（${completedCount}/${totalChunks}）…`,
    );
  };

  if (completedCount < totalChunks) {
    reportProgress(completedCount > 0 ? "断点续传" : undefined);
  }

  const queue: number[] = [];
  for (let i = 0; i < totalChunks; i++) {
    if (!results[i]) queue.push(i);
  }

  const maxChunkAttempts = 5;
  let fatalErr: unknown = null;

  async function worker() {
    while (queue.length > 0 && !fatalErr) {
      const idx = queue.shift()!;
      const expectedBytes = manifest.chunks[idx].bytes;
      const url = chunkUrls[idx];
      let chunkDone = false;
      let lastErr: unknown;

      for (let attempt = 1; attempt <= maxChunkAttempts && !fatalErr; attempt++) {
        try {
          if (attempt > 1) {
            reportProgress(`重试第 ${idx + 1} 块 ${attempt}/${maxChunkAttempts}`);
          }
          const bytes = await fetchBytesWithStallWatchdog(
            url,
            attempt === 1 ? "default" : "no-store",
            CHUNK_STALL_TIMEOUT_MS,
          );
          if (bytes.byteLength !== expectedBytes) {
            throw new Error(`分块 ${idx + 1} 大小不符 (${bytes.byteLength}/${expectedBytes})`);
          }
          results[idx] = bytes;
          completedCount++;
          completedBytes += bytes.byteLength;
          reportProgress();

          if (chunkCache) {
            try {
              await chunkCache.put(
                url,
                new Response(bytes.slice().buffer, {
                  status: 200,
                  headers: { "Content-Type": "application/wasm" },
                }),
              );
            } catch {
              // ignore storage errors
            }
          }
          chunkDone = true;
          break;
        } catch (err) {
          lastErr = err;
          if (attempt < maxChunkAttempts) {
            await new Promise((r) => window.setTimeout(r, 600 * attempt));
          }
        }
      }

      if (!chunkDone) {
        fatalErr = lastErr ?? new Error(`分块 ${idx + 1} 下载失败`);
      }
    }
  }

  const workerCount = Math.min(2, queue.length);
  await Promise.all(Array.from({ length: workerCount }, () => worker()));
  if (fatalErr) throw fatalErr;

  const full = new Uint8Array(manifest.totalBytes);
  let offset = 0;
  for (let i = 0; i < totalChunks; i++) {
    const part = results[i];
    if (!part) throw new Error(`分块 ${i + 1} 缺失`);
    full.set(part, offset);
    offset += part.byteLength;
  }

  if ("caches" in window) {
    void caches.delete(WASM_CHUNK_CACHE_NAME).catch(() => {});
  }
  return full;
}

async function fetchWasmBytesDirect(): Promise<Uint8Array> {
  const absUrl = new URL(wasmAssetUrl, window.location.href).toString();

  if ("caches" in window) {
    try {
      const cache = await caches.open(WASM_CACHE_NAME);
      const cached = await cache.match(absUrl);
      if (cached && cached.ok) {
        const buf = await cached.arrayBuffer();
        if (buf.byteLength > 100_000) {
          return new Uint8Array(buf);
        }
      }
    } catch {
      // ignore
    }
  }

  notifyWasmStage("正在准备下载加密内核…");
  let bytes: Uint8Array | null = null;
  const manifest = await fetchChunkManifest(absUrl);
  if (manifest) {
    bytes = await fetchWasmChunked(absUrl, manifest);
  } else {
    let lastErr: unknown;
    const maxAttempts = 3;
    for (let attempt = 1; attempt <= maxAttempts; attempt++) {
      try {
        notifyWasmStage(
          attempt === 1
            ? "正在下载加密内核（首次更新后将本地缓存）…"
            : `正在重试下载加密内核（第 ${attempt}/${maxAttempts} 次）…`,
        );
        const downloaded = await fetchBytesWithStallWatchdog(
          absUrl,
          attempt === 1 ? "default" : "no-store",
          SINGLE_STALL_TIMEOUT_MS,
          (received, exactTotal) => {
            if (exactTotal > 0 && received <= exactTotal) {
              const pct = Math.min(99, Math.round((received / exactTotal) * 100));
              notifyWasmStage(`正在下载加密内核 ${pct}%…`);
            } else {
              notifyWasmStage(`正在下载加密内核（已收 ${(received / 1024 / 1024).toFixed(1)} MB）…`);
            }
          },
        );
        if (downloaded.byteLength < 100_000) {
          throw new Error(`加密内核文件不完整（仅 ${downloaded.byteLength} 字节）`);
        }
        bytes = downloaded;
        break;
      } catch (err) {
        lastErr = err;
        if (attempt < maxAttempts) {
          await new Promise((r) => window.setTimeout(r, 800 * attempt));
        }
      }
    }
    if (!bytes) throw lastErr;
  }

  if ("caches" in window) {
    try {
      const cache = await caches.open(WASM_CACHE_NAME);
      const keys = await cache.keys();
      await Promise.all(
        keys
          .filter((k) => k.url.endsWith(".wasm") && k.url !== absUrl)
          .map((k) => cache.delete(k)),
      );
      await cache.put(
        absUrl,
        new Response(bytes.slice().buffer, {
          status: 200,
          headers: { "Content-Type": "application/wasm" },
        }),
      );
    } catch {
      // ignore storage quota errors
    }
  }

  return bytes;
}

export async function loadWasm(onStage?: (detail: string) => void): Promise<WasmLinkModule> {
  if (wasmReady) {
    return wasmBindings;
  }
  if (onStage) wasmStageListeners.add(onStage);
  try {
    if (!wasmPromise) {
      wasmPromise = (async () => {
        const mod: WasmLinkModule = wasmBindings;
        const bytes = await fetchWasmBytesDirect();
        notifyWasmStage("正在初始化加密内核…");
        await mod.default({ module_or_path: bytes });
        wasmReady = true;
        return mod;
      })().catch((err) => {
        wasmPromise = null;
        const msg = err instanceof Error ? err.message : String(err);
        throw new TransportError(
          "relay_unreachable",
          `加密内核下载中断（已保留已完成分块，点「重连」即可断点续传）：${msg}`,
        );
      });
    }
    return await wasmPromise;
  } finally {
    if (onStage) wasmStageListeners.delete(onStage);
  }
}

export function parseWasmError(err: unknown): TransportError {
  const raw = err instanceof Error ? err.message : String(err);
  try {
    const parsed = JSON.parse(raw) as { code?: string; message?: string; status?: number };
    const code = parsed.code;
    const message = parsed.message || raw;
    if (code === "unauthorized") return new TransportError("unauthorized", message, 401);
    if (code === "cancelled") return new TransportError("cancelled", message);
    if (code === "relay_unreachable") return new TransportError("relay_unreachable", message);
    if (code === "hub_offline") return new TransportError("hub_offline", message);
    if (code === "disconnected") return new TransportError("disconnected", message);
    if (code === "bad_config") return new TransportError("bad_config", message);
    return new TransportError("transport", message, parsed.status ?? 0);
  } catch {
    return new TransportError("transport", raw);
  }
}
