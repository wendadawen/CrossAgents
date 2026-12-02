export const CLIENT_NAME_KEY = "crossagents.client.name";

export type ClientNameValidation =
  | { ok: true; value: string }
  | { ok: false; error: string };

const CONTROL_CHAR_RE = /[\u0000-\u001F\u007F-\u009F]/;

function getStorage(): Storage | null {
  try {
    return typeof localStorage !== "undefined" ? localStorage : null;
  } catch {
    return null;
  }
}

/** Validates a client name matching Hub's exact Unicode rules: trimmed, 1–64 chars, no control chars. */
export function validateClientName(raw: string): ClientNameValidation {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: "客户端名称不能为空" };
  }
  if (Array.from(trimmed).length > 64) {
    return { ok: false, error: "客户端名称不能超过 64 个字符" };
  }
  if (CONTROL_CHAR_RE.test(trimmed)) {
    return { ok: false, error: "客户端名称不能包含控制字符" };
  }
  return { ok: true, value: trimmed };
}

/** Returns the default client display name for the current mobile/web platform. */
export function defaultClientName(platform?: "android" | "web"): string {
  if (platform === "android") return "我的 Android";
  const ua = typeof navigator !== "undefined" ? navigator.userAgent || "" : "";
  if (/iPhone|iPad|iPod/i.test(ua)) return "我的 iPhone";
  if (/Android/i.test(ua)) return "我的 Android";
  return "我的浏览器";
}

/** Reads the persisted client name from `localStorage`, falling back to the platform default. */
export function getClientName(platform?: "android" | "web"): string {
  const storage = getStorage();
  if (storage) {
    try {
      const saved = storage.getItem(CLIENT_NAME_KEY);
      if (saved) {
        const parsed = validateClientName(saved);
        if (parsed.ok) return parsed.value;
      }
    } catch {
      // ignore storage errors
    }
  }
  return defaultClientName(platform);
}

/** Validates and persists the client name to `localStorage`, returning the normalized value. */
export function setStoredClientName(raw: string): string {
  const res = validateClientName(raw);
  if (!res.ok) throw new Error(res.error);
  const storage = getStorage();
  if (storage) {
    try {
      storage.setItem(CLIENT_NAME_KEY, res.value);
    } catch {
      // ignore storage quota errors
    }
  }
  return res.value;
}
