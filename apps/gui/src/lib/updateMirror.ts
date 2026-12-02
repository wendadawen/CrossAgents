export type UpdateMirrorMode = "auto" | "direct" | "custom";

export interface UpdateMirrorConfig {
  mode: UpdateMirrorMode;
  customUrl: string;
  builtinMirrors: string[];
}

export const BUILTIN_UPDATE_MIRRORS: readonly string[] = [
  "https://ghfast.top/",
  "https://gh-proxy.org/",
];

const GITHUB_HOSTS = new Set([
  "github.com",
  "objects.githubusercontent.com",
  "release-assets.githubusercontent.com",
  "uploads.github.com",
  "raw.githubusercontent.com",
]);

/** Validates and normalizes an HTTPS GitHub mirror prefix to end with a single `/`. */
export function normalizeMirrorPrefix(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  if (parsed.protocol !== "https:" || !parsed.hostname) return null;
  const authority = trimmed.split("://")[1]?.split(/[/?#]/)[0] ?? "";
  if (
    authority.includes("@") ||
    parsed.username ||
    parsed.password ||
    parsed.search ||
    parsed.hash ||
    trimmed.includes("?") ||
    trimmed.includes("#")
  ) {
    return null;
  }
  return parsed.toString().replace(/\/+$/, "") + "/";
}

/** Prefixes GitHub asset/release URLs with `prefix` when non-null and targeting GitHub hosts. */
export function applyMirrorPrefix(targetUrl: string, prefix: string | null): string {
  if (!prefix) return targetUrl;
  const cleanPrefix = normalizeMirrorPrefix(prefix);
  if (!cleanPrefix) return targetUrl;
  let parsed: URL;
  try {
    parsed = new URL(targetUrl);
  } catch {
    return targetUrl;
  }
  if (parsed.protocol !== "https:" || !GITHUB_HOSTS.has(parsed.hostname.toLowerCase())) {
    return targetUrl;
  }
  return `${cleanPrefix}${targetUrl}`;
}

/** Returns ordered, deduplicated candidate URLs for checking or downloading an update. */
export function buildMirrorCandidates(
  targetUrl: string,
  cfg: Pick<UpdateMirrorConfig, "mode" | "customUrl"> & { builtinMirrors?: readonly string[] },
): string[] {
  const builtins = (cfg.builtinMirrors ?? BUILTIN_UPDATE_MIRRORS)
    .map(normalizeMirrorPrefix)
    .filter((v): v is string => v !== null);
  const custom = normalizeMirrorPrefix(cfg.customUrl);

  const prefixes: Array<string | null> = [];
  if (cfg.mode === "custom") {
    if (custom) prefixes.push(custom);
    for (const b of builtins) prefixes.push(b);
    prefixes.push(null);
  } else if (cfg.mode === "auto") {
    for (const b of builtins) prefixes.push(b);
    prefixes.push(null);
  } else {
    prefixes.push(null);
  }

  const out: string[] = [];
  for (const prefix of prefixes) {
    const candidate = applyMirrorPrefix(targetUrl, prefix);
    if (!out.includes(candidate)) out.push(candidate);
  }
  return out;
}
