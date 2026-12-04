export type ScrollGeometry = { top: number; height: number; client: number; width: number };
export type ScrollInput = "up" | "down" | "scrollbar";

const AT_BOTTOM = 60;
const bottom = ({ height, client }: ScrollGeometry) => Math.max(0, height - client);
const sameSize = (a: ScrollGeometry, b: ScrollGeometry) => a.height === b.height && a.client === b.client && a.width === b.width;

/** Owns following intent. Layout samples report geometry, while input authorizes user scrolling. */
export class ScrollAnchor {
  private previous?: ScrollGeometry;
  private gesture?: ScrollInput;
  private follow: boolean;

  constructor(follow: boolean) {
    this.follow = follow;
  }

  get following(): boolean {
    return this.follow;
  }

  browse() {
    this.follow = false;
    this.endInput();
  }

  input(direction: ScrollInput, geometry: ScrollGeometry) {
    this.record(geometry);
    this.gesture = direction;
    // Release the anchor before the default upward scroll, including when layout changes
    // before the resulting scroll event. A downward gesture at the bottom can rejoin it.
    if (direction === "up" && geometry.top > 0) this.follow = false;
    if (direction === "down" && bottom(geometry) - geometry.top < 1) this.follow = true;
  }

  endInput() {
    this.gesture = undefined;
  }

  record(geometry: ScrollGeometry) {
    this.previous = geometry;
  }

  /** Accept movement only during input and against the same scroll range. */
  scroll(next: ScrollGeometry): boolean {
    const previous = this.previous;
    if (!this.gesture || !previous || !sameSize(previous, next)) return false;
    const delta = next.top - previous.top;
    if (Math.abs(delta) < 1) return false;
    if (delta < 0 && this.gesture !== "down") this.follow = false;
    else if (delta > 0 && this.gesture !== "up") this.follow ||= bottom(next) - next.top < AT_BOTTOM;
    else return false;
    this.record(next);
    return true;
  }

  /** A transient clamp may leave a gap even when the final dimensions match the previous sample. */
  layout(next: ScrollGeometry): number | null {
    return this.following ? bottom(next) : null;
  }
}
