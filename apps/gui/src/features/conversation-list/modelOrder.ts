// 本机保存的对话排序（由 shell/listOrder.ts 挪来；上移 / 下移改成按拖动的目标位置重排）。
//
// 排序是一串键。在里面的按位置排；不在里面的（新对话、刚出现的项目）保持原来的顺序，
// 排在最前，所以新对话仍然出现在最上面。

/** `items` 按 `order` 排：order 里没有的先按原样，其余按它们在 order 里的位置。 */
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
 * 把 `key` 拖到 `shown`（一个列表现在显示的键，已经 applyOrder）的第 `to` 个位置（拖到那里，原来在那里的往后让）的新排序；
 * 位置没变、键不在列表里时为 null。`to` 超出范围按两端算。显示出来的每个键都有了位置，
 * 列表保持人留下的样子；order 里原有的、不在这个列表里的键保留。
 */
export function moveTo(shown: readonly string[], order: readonly string[], key: string, to: number): string[] | null {
  const from = shown.indexOf(key);
  if (from < 0 || !Number.isFinite(to)) return null;
  const target = Math.min(Math.max(Math.trunc(to), 0), shown.length - 1);
  if (target === from) return null;
  const next = shown.filter((k) => k !== key);
  next.splice(target, 0, key);
  const mine = new Set(next);
  return [...next, ...order.filter((k) => !mine.has(k))];
}
