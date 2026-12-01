import { useMedia } from "./media";

export const NARROW_QUERY = "(max-width: 759px)";

/** True when viewport acts as a narrow single-column mobile shell (< 760px). */
export function useIsNarrow(): boolean {
  return useMedia(NARROW_QUERY);
}
