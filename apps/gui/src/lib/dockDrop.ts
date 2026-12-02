import type { DockId } from "./docks.ts";

export type Rect = { left: number; top: number; right: number; bottom: number };
export type Strip = { dock: DockId; rect: Rect; tabs: { id: string; left: number; right: number }[] };
export type Drop = { dock: DockId; index?: number; zone: Rect; marker?: number };

const inside = (r: Rect, x: number, y: number) => x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;

/** The lower part of the conversations a new bottom dock takes; the part on the right a new right dock takes. */
const NEW_BOTTOM = 0.35;
const NEW_RIGHT = 1 / 3;

/**
 * Where a tab dragged to (x, y) would land. Over a row of tabs: between them. Over a dock: at its
 * end. Over the edges of the conversations, a dock not showing would open there.
 */
export function dropTarget(x: number, y: number, tab: string, at: { strips: Strip[]; right: Rect | null; bottom: Rect | null; center: Rect }): Drop | null {
  for (const strip of at.strips) {
    if (!inside(strip.rect, x, y)) continue;
    const others = strip.tabs.filter((t) => t.id !== tab);
    const index = others.filter((t) => (t.left + t.right) / 2 < x).length;
    const marker = others.length === 0 ? strip.rect.left + 6 : index < others.length ? others[index].left : others[others.length - 1].right;
    return { dock: strip.dock, index, zone: strip.rect, marker };
  }
  if (at.right && inside(at.right, x, y)) return { dock: "right", zone: at.right };
  if (at.bottom && inside(at.bottom, x, y)) return { dock: "bottom", zone: at.bottom };
  if (!inside(at.center, x, y)) return null;
  const { left, top, right, bottom } = at.center;
  const lower = bottom - (bottom - top) * NEW_BOTTOM;
  if (!at.bottom && y >= lower) return { dock: "bottom", zone: { left, top: lower, right, bottom } };
  const side = right - (right - left) * NEW_RIGHT;
  if (!at.right && x >= side) return { dock: "right", zone: { left: side, top, right, bottom: at.bottom ? bottom : lower } };
  return null;
}
