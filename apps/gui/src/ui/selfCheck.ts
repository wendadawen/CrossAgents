// A self-check's result is news only for a while: within RECENT_CHECK_MS of `at` its line shows;
// after that it goes into a hover tip, 「上次自检 · 3 小时前 · 自检通过」 (the dot keeps its colour).

export const RECENT_CHECK_MS = 10 * 60 * 1000;

export function checkIsRecent(at: string | null | undefined, now = Date.now()): boolean {
  if (!at) return false;
  const t = Date.parse(at);
  return Number.isFinite(t) && now - t < RECENT_CHECK_MS;
}

/** "刚刚", "5 分钟", "3 小时", "2 天" (+ 前). */
export function checkAgo(at: string, now = Date.now()): string {
  const s = Math.max(0, (now - Date.parse(at)) / 1000);
  if (s < 60) return "刚刚";
  if (s < 3600) return `${Math.floor(s / 60)} 分钟前`;
  if (s < 86400) return `${Math.floor(s / 3600)} 小时前`;
  return `${Math.floor(s / 86400)} 天前`;
}

/** 「上次自检 · 3 小时前 · 自检通过」; without a time, just the result. */
export function lastCheckTip(at: string | null | undefined, result: string): string {
  return ["上次自检", at && Number.isFinite(Date.parse(at)) ? checkAgo(at) : undefined, result].filter(Boolean).join(" · ");
}
