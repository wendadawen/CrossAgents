import { ArrowLeft } from "lucide-react";
import { stepBack, useRoute } from "../router";

/** The back icon of every page pushed on a tab, only on narrow screens (< 760px): 44×44 (phone.css). */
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
      onClick={onClick ?? (() => stepBack(route))}
      aria-label={label}
      title={label}
    >
      <ArrowLeft size={20} />
    </button>
  );
}
