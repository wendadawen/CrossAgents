import { useMedia } from "./media";

export const NARROW_QUERY = "(max-width: 759px)";
export const WIDE_QUERY = "(min-width: 1080px)";

/** True when viewport acts as a narrow single-column mobile shell (< 760px). */
export function useIsNarrow(): boolean {
  return useMedia(NARROW_QUERY);
}

/** True when viewport is wide enough for 3-column node cards & comfortable side panels. */
export function useIsWide(): boolean {
  return useMedia(WIDE_QUERY);
}
