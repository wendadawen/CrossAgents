import { ArrowLeft } from "lucide-react";
import { dismissTopOverlay } from "../lib/backStack";
import { stepBack, useRoute } from "../state/router";

/** The back icon of every page pushed on a tab, only on narrow screens (< 720px): 44×44. */
export function NarrowBackButton({
  onClick,
  label = "返回",
}: {
  onClick?: () => void;
  label?: string;
}) {
  const route = useRoute();
  return (
    <button
      type="button"
      className="ghost icon small ca-only-narrow ca-back-btn"
      onClick={() => { if (!dismissTopOverlay()) (onClick ?? (() => stepBack(route)))(); }}
      aria-label={label}
      title={label}
    >
      <ArrowLeft size={20} />
    </button>
  );
}
