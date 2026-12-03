// A successful self-check is news only for a while. A failed check stays visible until replaced.
export const RECENT_CHECK_MS = 10 * 60 * 1000;

function checkIsRecent(at: string | null | undefined, now: number): boolean {
  if (!at) return false;
  const t = Date.parse(at);
  return Number.isFinite(t) && now - t < RECENT_CHECK_MS;
}

/** "刚刚", "5 分钟", "3 小时", "2 天" (+ 前). */
function checkAgo(at: string, now: number): string {
  const s = Math.max(0, (now - Date.parse(at)) / 1000);
  if (s < 60) return "刚刚";
  if (s < 3600) return `${Math.floor(s / 60)} 分钟前`;
  if (s < 86400) return `${Math.floor(s / 3600)} 小时前`;
  return `${Math.floor(s / 86400)} 天前`;
}

export function selfCheckWord(status: string): string {
  switch (status) {
    case "ok": return "自检通过";
    case "auth_required": return "未登录";
    case "quota_error": return "额度不足";
    case "network_error": return "网络受阻";
    case "protocol_failed": return "协议异常";
    default: return "自检失败";
  }
}

/** Shared default status and full on-demand diagnostic for CLI and account checks. */
export function presentSelfCheck({ checking, status, checkedAt, message, latencyMs }: {
  checking?: boolean;
  status?: string | null;
  checkedAt?: string | null;
  message?: string | null;
  latencyMs?: number | null;
}, now = Date.now()): { line?: string; detail?: string } {
  const word = status ? selfCheckWord(status) : undefined;
  const line = checking ? "正在自检…" : status && (status !== "ok" || checkIsRecent(checkedAt, now)) ? word : undefined;
  const detail = word ? [
    "上次自检",
    checkedAt && Number.isFinite(Date.parse(checkedAt)) ? checkAgo(checkedAt, now) : undefined,
    word,
    message,
    latencyMs != null ? `${(latencyMs / 1000).toFixed(1)}s` : undefined,
  ].filter(Boolean).join(" · ") : undefined;
  return { line, detail };
}
