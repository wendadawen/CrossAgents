// Hub files arrive in bounded base64 chunks. All clients assemble the same verified Blob.
import type { MediaKind } from "@bindings/MediaKind";
import { api, errorText } from "../api.ts";
import { getActiveHostScopeId, registerHostScoped } from "./hostScope.ts";

export interface LoadedMedia {
  url: string;
  blob: Blob;
  mime: string;
  name: string;
  size: number;
  kind?: MediaKind;
  text?: string;
}

type Progress = (loaded: number, total: number) => void;
type Chunk = { size: number; offset?: number; data: string; eof?: boolean };
type MediaMetadata = { mime: string; name: string; kind?: MediaKind; previewText: boolean };

const CHUNK_BYTES = 3 * 1024 * 1024;
const MAX_CACHE_ENTRIES = 48;
const TEXT_PREVIEW_LIMIT = 512 * 1024;

const cache = new Map<string, LoadedMedia>();
const inFlight = new Map<string, { promise: Promise<LoadedMedia>; listeners: Set<Progress>; progress: { loaded: number; total: number } }>();
let scopeVersion = 0;
registerHostScoped({ onSwitch() {
  scopeVersion++;
  for (const media of cache.values()) URL.revokeObjectURL(media.url);
  cache.clear();
  inFlight.clear();
} });

function decodeBase64(b64: string): Uint8Array<ArrayBuffer> {
  const binary = atob(b64);
  const bytes = new Uint8Array(new ArrayBuffer(binary.length));
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

function storeCache(key: string, entry: LoadedMedia) {
  cache.set(key, entry);
  while (cache.size > MAX_CACHE_ENTRIES) {
    const oldestKey = cache.keys().next().value;
    if (oldestKey === undefined) break;
    const oldest = cache.get(oldestKey);
    cache.delete(oldestKey);
    if (oldest) URL.revokeObjectURL(oldest.url);
  }
}

export function getCachedMedia(key: string): LoadedMedia | undefined {
  const hit = cache.get(key);
  if (hit) {
    cache.delete(key);
    cache.set(key, hit);
  }
  return hit;
}

export function mediaCacheKey(agent: string, path: string): string {
  return JSON.stringify([getActiveHostScopeId(), "media", agent, path]);
}

export function attachmentCacheKey(agent: string, id: string): string {
  return JSON.stringify([getActiveHostScopeId(), "attachment", agent, id]);
}

async function loadChunks<T extends Chunk>(
  key: string,
  fetchChunk: (offset: number) => Promise<T>,
  metadataOf: (chunk: T) => MediaMetadata,
  onProgress?: Progress,
): Promise<LoadedMedia> {
  const hit = getCachedMedia(key);
  if (hit) {
    onProgress?.(hit.size, hit.size);
    return hit;
  }
  const existing = inFlight.get(key);
  if (existing) {
    if (onProgress) {
      existing.listeners.add(onProgress);
      if (existing.progress.total) onProgress(existing.progress.loaded, existing.progress.total);
    }
    return existing.promise;
  }

  const listeners = new Set<Progress>();
  if (onProgress) listeners.add(onProgress);
  const version = scopeVersion;
  const checkScope = () => {
    if (version !== scopeVersion) throw new Error("Hub 已切换，请重新加载文件");
  };
  const progress = { loaded: 0, total: 0 };
  const task = (async () => {
    const parts: Uint8Array<ArrayBuffer>[] = [];
    let offset = 0;
    let total: number | undefined;
    let metadata: MediaMetadata | undefined;
    while (true) {
      checkScope();
      const chunk = await fetchChunk(offset);
      checkScope();
      if (!Number.isSafeInteger(chunk.size) || chunk.size < 0 || (total !== undefined && total !== chunk.size)) {
        throw new Error("文件大小已变化，请重新加载");
      }
      if ((chunk.offset ?? 0) !== offset) throw new Error("文件分块位置错误，请重新加载");
      total = chunk.size;
      const current = metadataOf(chunk);
      if (metadata && (metadata.name !== current.name || metadata.mime !== current.mime || metadata.kind !== current.kind)) {
        throw new Error("文件类型已变化，请重新加载");
      }
      metadata ??= current;
      const decoded = decodeBase64(chunk.data);
      const end = offset + decoded.byteLength;
      if (end > total || (chunk.eof !== undefined && chunk.eof !== (end === total)) || (end < total && decoded.byteLength === 0)) {
        throw new Error("文件传输不完整，请重新加载");
      }
      parts.push(decoded);
      offset = end;
      progress.loaded = offset;
      progress.total = total;
      for (const listener of listeners) listener(offset, total);
      if (end === total) break;
    }
    const { mime, name, kind, previewText } = metadata;
    const blob = new Blob(parts, { type: mime });
    const text = previewText && blob.size <= TEXT_PREVIEW_LIMIT ? await blob.text().catch(() => undefined) : undefined;
    checkScope();
    const entry: LoadedMedia = { url: URL.createObjectURL(blob), blob, mime, name, size: blob.size, kind, text };
    storeCache(key, entry);
    return entry;
  })();
  const flight = { promise: task, listeners, progress };
  inFlight.set(key, flight);
  try {
    return await task;
  } finally {
    if (inFlight.get(key) === flight) inFlight.delete(key);
  }
}

export function loadAgentMedia(agent: string, path: string, onProgress?: Progress): Promise<LoadedMedia> {
  return loadChunks(mediaCacheKey(agent, path),
    (offset) => api.agentMedia(agent, path, { offset, limit: CHUNK_BYTES }),
    (chunk) => ({
      mime: chunk.mime,
      name: chunk.name || path.split(/[\\/]/).pop() || "file",
      kind: chunk.kind,
      previewText: chunk.kind === "text",
    }), onProgress);
}

export function loadAttachmentBlob(agent: string, id: string, name: string, declaredMime?: string, onProgress?: Progress): Promise<LoadedMedia> {
  return loadChunks(attachmentCacheKey(agent, id),
    (offset) => api.attachment(agent, id, { offset, limit: CHUNK_BYTES }),
    (chunk) => {
      const mime = chunk.mime === "text/plain" && declaredMime ? declaredMime : chunk.mime || declaredMime || "application/octet-stream";
      return { mime, name, previewText: mime.startsWith("text/") || mime === "application/json" };
    }, onProgress);
}

export async function loadAttachmentImage(agent: string, id: string): Promise<{ mime: string; data: string }> {
  return api.attachment(agent, id);
}

export function mediaErrorText(err: unknown): string {
  return errorText(err);
}
