// The order the person gives the conversation list by hand (a phone's row menu: 上移 / 下移,
// 分组上移 / 分组下移). Pure, so it is tested on its own (listOrder.test.ts).
//
// An order is a list of keys. What is in it sorts by its place there; what is not (a new
// conversation, a project that just appeared) keeps its own order and comes first, so a new
// conversation still shows up on top.

/** `items` in `order`: the ones it does not name first, as they came, then the rest by their place in it. */
export function applyOrder<T>(items: readonly T[], keyOf: (item: T) => string, order: readonly string[]): T[] {
  const at = new Map(order.map((k, i) => [k, i]));
  const loose: T[] = [];
  const placed: { item: T; i: number }[] = [];
  for (const item of items) {
    const i = at.get(keyOf(item));
    if (i === undefined) loose.push(item);
    else placed.push({ item, i });
  }
  placed.sort((a, b) => a.i - b.i);
  return [...loose, ...placed.map((p) => p.item)];
}

/**
 * The order after moving `key` one place up (`by` -1) or down (+1) among `shown` (the keys of
 * one list as it shows now, after `applyOrder`); null when it is already at that end. Every key
 * shown gets its place, so the list stays as the person left it; keys the order already had
 * elsewhere keep theirs.
 */
export function moveKey(shown: readonly string[], order: readonly string[], key: string, by: -1 | 1): string[] | null {
  const from = shown.indexOf(key);
  const to = from + by;
  if (from < 0 || to < 0 || to >= shown.length) return null;
  const next = [...shown];
  [next[from], next[to]] = [next[to], next[from]];
  const mine = new Set(next);
  return [...next, ...order.filter((k) => !mine.has(k))];
}
