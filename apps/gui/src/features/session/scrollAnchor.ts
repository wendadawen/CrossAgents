export type ScrollGeometry = { top: number; height: number; client: number; width: number };

const AT_BOTTOM = 60;
const bottom = ({ height, client }: ScrollGeometry) => Math.max(0, height - client);
const sameSize = (a: ScrollGeometry, b: ScrollGeometry) => a.height === b.height && a.client === b.client && a.width === b.width;

/** Owns following intent independently of the scroll events emitted by layout and our own writes. */
export class ScrollAnchor {
  private previous?: ScrollGeometry;
  private follow: boolean;

  constructor(follow: boolean) {
    this.follow = follow;
  }

  get following(): boolean {
    return this.follow;
  }

  browse() {
    this.follow = false;
  }

  record(geometry: ScrollGeometry) {
    this.previous = geometry;
  }

  /** A real scroll movement can change intent; resizing and clamping cannot. */
  scroll(next: ScrollGeometry): boolean {
    const previous = this.previous;
    if (!previous) return false;
    if (!sameSize(previous, next)) {
      // Native anchoring is disabled while following. An upward displacement beyond the
      // browser's clamp is a scroll even when a resize lands in the same frame.
      if (!this.following || next.top >= Math.min(previous.top, bottom(next)) - 1) return false;
      this.browse();
    } else {
      if (Math.abs(next.top - previous.top) < 1) return false;
      this.follow = (this.following || next.top > previous.top) && bottom(next) - next.top < AT_BOTTOM;
    }
    this.record(next);
    return true;
  }

  /** New layout returns its bottom target, null for reading history, or undefined if unchanged. */
  layout(next: ScrollGeometry): number | null | undefined {
    if (this.previous && sameSize(this.previous, next)) return undefined;
    // A user movement can arrive before the ResizeObserver callback or scroll event.
    this.scroll(next);
    return this.following ? bottom(next) : null;
  }
}
