// 干净重来的提示：hub 给的原话「旧版数据已移到 <路径>，账号要重新登录」，路径用来做「已关掉」的键。

const PATH = /^(.*?移到\s*)(.+?)([，,]\s*账号.*)?$/s;

export type FreshStartParts = { before: string; path: string; after: string };

/** 把原话拆成「路径前 / 路径 / 路径后」；认不出路径时整句当作前缀。 */
export function splitFreshStart(text: string): FreshStartParts {
  const m = PATH.exec(text);
  if (!m) return { before: text, path: "", after: "" };
  return { before: m[1], path: m[2], after: m[3] ?? "" };
}

/** 路径太长时中间省略，头尾各留一截。 */
export function ellipsizeMiddle(path: string, max = 24): string {
  if (path.length <= max) return path;
  const keep = max - 1;
  const head = Math.ceil(keep / 2);
  return `${path.slice(0, head)}…${path.slice(path.length - (keep - head))}`;
}

export const freshStartKey = (text: string) => `ca.fresh-start-closed:${splitFreshStart(text).path || text}`;

export function isFreshStartClosed(text: string): boolean {
  try {
    return window.localStorage.getItem(freshStartKey(text)) === "1";
  } catch {
    return false;
  }
}

export function closeFreshStart(text: string): void {
  try {
    window.localStorage.setItem(freshStartKey(text), "1");
  } catch {
    // 存不了就只在这次打开里关掉
  }
}
