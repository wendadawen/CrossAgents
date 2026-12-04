// The time a conversation row shows (v3): today a clock time, yesterday 昨天, this week the
// weekday, older the month and day. Never a sentence: the exact time is in the row's tooltip.

const WEEKDAYS = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
const pad = (n: number) => String(n).padStart(2, "0");

/** Compare persisted RFC3339 instants, preserving the Hub's sub-millisecond precision. */
export function compareInstants(a: string, b: string): number {
  const ms = Date.parse(a) - Date.parse(b);
  if (ms) return ms;
  const nanos = (iso: string) => Number((iso.match(/\.(\d+)/)?.[1] ?? "").padEnd(9, "0").slice(0, 9));
  return nanos(a) - nanos(b);
}

export function listTime(iso: string, now: Date = new Date()): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "";
  // Compare calendar dates in the client zone, independent of the length of a local day.
  const calendarDay = (d: Date) => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / 86_400_000;
  const days = calendarDay(now) - calendarDay(at);
  if (days <= 0) return `${pad(at.getHours())}:${pad(at.getMinutes())}`;
  if (days === 1) return "昨天";
  if (days < 7) return WEEKDAYS[at.getDay()];
  if (at.getFullYear() === now.getFullYear()) return `${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
  return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
}

export function listTimeTitle(iso: string): string {
  return new Date(iso).toLocaleString("zh-CN", {
    year: "numeric", month: "2-digit", day: "2-digit",
    hour: "2-digit", minute: "2-digit", second: "2-digit",
    hourCycle: "h23", timeZoneName: "short",
  });
}
