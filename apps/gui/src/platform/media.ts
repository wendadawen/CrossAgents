import { getTarget } from "./target.ts";

type TauriCore = { invoke<T>(command: string, args: Record<string, unknown>): Promise<T> };
type Progress = (loaded: number, total: number) => void;

function androidMediaCore(): TauriCore | undefined {
  if (getTarget() !== "android" || typeof window === "undefined") return undefined;
  return (window as Window & { __TAURI__?: { core?: TauriCore } }).__TAURI__?.core;
}

/** Stage a verified Blob in bounded IPC requests and wait for Android's document picker. */
async function saveNativeMedia(core: TauriCore, blob: Blob, name: string, onProgress: Progress): Promise<boolean> {
  const { id } = await core.invoke<{ id: string }>("media_save", {
    request: { action: "begin", name, mime: blob.type, size: blob.size },
  });
  try {
    const chunkBytes = 256 * 1024;
    onProgress(0, blob.size);
    for (let offset = 0; offset < blob.size; offset += chunkBytes) {
      const bytes = new Uint8Array(await blob.slice(offset, offset + chunkBytes).arrayBuffer());
      let binary = "";
      for (let i = 0; i < bytes.length; i += 8192) {
        binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
      }
      await core.invoke("media_save", { request: { action: "append", id, offset, data: btoa(binary) } });
      onProgress(offset + bytes.length, blob.size);
    }
    const { saved } = await core.invoke<{ saved: boolean }>("media_save", { request: { action: "finish", id } });
    return saved;
  } catch (error) {
    await core.invoke("media_save", { request: { action: "abort", id } }).catch(() => {});
    throw error;
  }
}

/** Native Android reports confirmed save/cancellation; browsers hand the Blob to their download manager. */
export async function downloadMedia(blob: Blob, name: string, onProgress: Progress): Promise<"saved" | "cancelled" | "started"> {
  const core = androidMediaCore();
  if (core) return await saveNativeMedia(core, blob, name, onProgress) ? "saved" : "cancelled";
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = name || "download";
  anchor.style.display = "none";
  document.body.appendChild(anchor);
  try {
    anchor.click();
    return "started";
  } finally {
    anchor.remove();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  }
}
