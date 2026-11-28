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

export function formatExitBadge(exit?: ExitProbeInfo | null): {
  text: string;
  tone: ExitBadgeTone;
  routeLabel?: string;
} {
  if (!exit) {
    return { text: "尚未实测 IP", tone: "idle" };
  }
  if (!exit.ip) {
    return {
      text: exit.error ? "检测失败" : "未能测到出口 IP",
      tone: "warn",
    };
  }
  const region = exit.country ? `[${exit.country.toUpperCase()}] ` : "";
  const rtt = exit.latency_ms != null ? ` · ${exit.latency_ms}ms` : "";
  const routeLabel = exit.via_proxy ? "经代理" : "直连";
  if (isChinaCountry(exit.country)) {
    return {
      text: `${region}${exit.ip} · 国内 IP${rtt}`,
      tone: "cn",
      routeLabel,
    };
  }
  return {
    text: `${region}${exit.ip}${rtt}`,
    tone: exit.via_proxy ? "ok" : "warn",
    routeLabel,
  };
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
  if (trimmed.toLowerCase() === "direct") return "直连";
  return maskProxyUrl(trimmed).replace(/^https?:\/\//i, "");
}

export function formatProxyOptionLabel(
  candidate: EgressCandidate,
  perspective: HubPerspective = { remote: false },
): string {
  const label = formatEgressLabel(candidate.label, candidate.source, perspective);
  if (candidate.ip) {
    const region = candidate.country ? `[${candidate.country}] ` : "";
    const rtt = candidate.latency_ms != null ? ` · ${candidate.latency_ms}ms` : "";
    return `${region}${candidate.ip} · ${label}${rtt}`;
  }
  return label;
}

export function formatProxyChoiceLabel(
  proxy?: string | null,
  candidates: readonly EgressCandidate[] = [],
  perspective: HubPerspective = { remote: false },
): string {
  const trimmed = proxy?.trim();
  if (!trimmed) return "跟随默认";
  if (trimmed.toLowerCase() === "direct") return "直连";
  const hit = candidates.find((c) => c.value.toLowerCase() === trimmed.toLowerCase());
  if (hit) {
    return formatEgressLabel(hit.label, hit.source, perspective);
  }
  return shortProxyAddress(trimmed);
}
