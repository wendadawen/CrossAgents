import { ArrowLeft } from "lucide-react";
import { backToRoot, useRoute } from "../router";

/** Compact back button displayed inside `.topbar` only on narrow detail screens (< 760px). */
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
      onClick={onClick ?? (() => backToRoot(route))}
      aria-label={label}
      title={label}
    >
      <ArrowLeft size={16} />
    </button>
  );
}
