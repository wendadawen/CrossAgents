import { writePlatformClipboard } from "../platform/desktop.ts";

export function writeClipboard(text: string): Promise<void> {
  return writePlatformClipboard(text)
    ?? navigator.clipboard?.writeText(text)
    ?? Promise.reject(new Error("剪贴板不可用"));
}
