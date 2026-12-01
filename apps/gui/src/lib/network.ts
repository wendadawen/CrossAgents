import type { EgressCandidate } from "@bindings/EgressCandidate";
import type { ExitProbeInfo } from "@bindings/ExitProbeInfo";
import { formatEgressLabel, type HubPerspective } from "./perspective.ts";

export const CN_GUARD_CANDIDATE_PROVIDERS = [
  "claude",
  "codex",
  "antigravity",
  "cursor",
  "codebuddy",
  "qoder",
] as const;

const PROVIDER_TITLES: Record<string, string> = {
  claude: "Claude",
  codex: "Codex",
  antigravity: "Antigravity",
  cursor: "Cursor",
  codebuddy: "CodeBuddy",
  qoder: "Qoder",
};

export function providerDisplayName(provider: string): string {
  return PROVIDER_TITLES[provider] ?? provider;
}

export function isChinaCountry(country?: string | null): boolean {
  return country?.trim().toUpperCase() === "CN";
}

export type ExitBadgeTone = "ok" | "cn" | "warn" | "idle";

/**
 * The exit as one short line: region and latency, never the IP (a phone has no room for it, and
 * the address is nobody's business on a shared screen). `routeLabel` says 无代理 or 经代理.
 */
export function formatExitBadge(exit?: ExitProbeInfo | null): {
  text: string;
  tone: ExitBadgeTone;
  routeLabel?: string;
} {
  if (!exit) {
    return { text: "未测", tone: "idle" };
  }
  if (!exit.ip) {
    return {
      text: exit.error ? "检测失败" : "未测到出口",
      tone: "warn",
    };
  }
  const region = exit.country ? exit.country.toUpperCase() : "未知地区";
  const rtt = exit.latency_ms != null ? ` · ${exit.latency_ms}ms` : "";
  const routeLabel = exit.via_proxy ? "经代理" : "无代理";
  if (isChinaCountry(exit.country)) {
    return { text: `${region} 国内${rtt}`, tone: "cn", routeLabel };
  }
  return {
    text: `${region}${rtt}`,
    tone: exit.via_proxy ? "ok" : "warn",
    routeLabel,
  };
}

const SOURCE_NAMES: Record<string, string> = {
  system: "系统代理",
  env: "环境变量",
  custom: "自定义代理",
  local: "本机代理",
  direct: "无代理",
};

/** Whether `text` carries any part of an address: a scheme, credentials, a host or an IP. */
function looksLikeAddress(text: string): boolean {
  return /:\/\/|@|\d{1,3}(\.\d{1,3}){3}|[a-z0-9-]+\.[a-z]{2,}(:\d+)?/i.test(text);
}

/**
 * A proxy's name for the picker, with nothing of its address in it: the hub labels a proxy
 * `名称 (地址)` or just the address, so the part in brackets goes and an address alone becomes the
 * kind of proxy it is (自定义代理, 系统代理…). `本机 :7890` stays: a local port is no secret.
 */
export function proxyName(
  candidate: Pick<EgressCandidate, "label" | "source" | "value">,
  perspective: HubPerspective = { remote: false },
): string {
  const fallback = SOURCE_NAMES[candidate.source] ?? "代理";
  const bare = candidate.label.replace(/\s*[(（][^()（）]*[)）]\s*$/, "").trim();
  const name = !bare || looksLikeAddress(bare) ? fallback : bare;
  return formatEgressLabel(name, candidate.source, perspective);
}

/** The name for a configured proxy value that is not among the candidates. */
export function proxyValueName(value?: string | null): string {
  const trimmed = value?.trim();
  if (!trimmed) return "自动";
  if (trimmed.toLowerCase() === "direct") return "无代理";
  return "自定义代理";
}

/** Redacts embedded `user:pass@` passwords in proxy URLs before rendering in the UI. */
export function maskProxyUrl(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed || trimmed.toLowerCase() === "direct") return trimmed;
  const schemeIdx = trimmed.indexOf("://");
  const scheme = schemeIdx >= 0 ? trimmed.slice(0, schemeIdx + 3) : "";
  const rest = schemeIdx >= 0 ? trimmed.slice(schemeIdx + 3) : trimmed;
  const slashIdx = rest.search(/[/?#]/);
  const authority = slashIdx >= 0 ? rest.slice(0, slashIdx) : rest;
  const suffix = slashIdx >= 0 ? rest.slice(slashIdx) : "";
  const atIdx = authority.lastIndexOf("@");
  if (atIdx < 0) return trimmed;
  const creds = authority.slice(0, atIdx);
  const hostPort = authority.slice(atIdx + 1);
  const colonIdx = creds.indexOf(":");
  const maskedCreds = colonIdx >= 0 ? `${creds.slice(0, colonIdx)}:***` : "***";
  return `${scheme}${maskedCreds}@${hostPort}${suffix}`;
}

export function shortProxyAddress(proxy?: string | null): string {
  const trimmed = proxy?.trim();
  if (!trimmed) return "自动";
  if (trimmed.toLowerCase() === "direct") return "无代理";
  return maskProxyUrl(trimmed).replace(/^https?:\/\//i, "");
}

/** One picker line in words: `HK · 名称 · 85ms`. No IP, no address. */
export function formatProxyOptionLabel(
  candidate: EgressCandidate,
  perspective: HubPerspective = { remote: false },
): string {
  const name = proxyName(candidate, perspective);
  const region = candidate.country ? `${candidate.country.toUpperCase()} · ` : "";
  const rtt = candidate.latency_ms != null ? ` · ${candidate.latency_ms}ms` : candidate.ip ? "" : " · 不通";
  return `${region}${name}${rtt}`;
}

export function formatProxyChoiceLabel(
  proxy?: string | null,
  candidates: readonly EgressCandidate[] = [],
  perspective: HubPerspective = { remote: false },
): string {
  const trimmed = proxy?.trim();
  if (!trimmed) return "跟随默认";
  if (trimmed.toLowerCase() === "direct") return "无代理";
  const hit = candidates.find((c) => c.value.toLowerCase() === trimmed.toLowerCase());
  if (hit) return proxyName(hit, perspective);
  return proxyValueName(trimmed);
}
