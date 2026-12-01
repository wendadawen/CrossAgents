import { useEffect, useRef, useState, type ReactNode } from "react";
import { Check, Copy, X } from "lucide-react";
import { writeClipboard } from "../lib/clipboard";

/**
 * Copies `text` and says what happened: "已复制" when the clipboard took it, "复制失败" when it
 * refused (no permission, no secure context) — a failed copy never reads as a success. `children`
 * replaces the icon in front of the word, for a control that shows what it copies.
 */
export function CopyButton({
  text,
  label = "复制",
  title = "复制 markdown 原文",
  className,
  iconOnly = false,
  children,
}: {
  text: string;
  /** The word before anything is copied; the state words replace it. */
  label?: string;
  title?: string;
  className?: string;
  iconOnly?: boolean;
  children?: ReactNode;
}) {
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const copy = async () => {
    clearTimeout(timer.current);
    try {
      await writeClipboard(text);
      setState("copied");
      timer.current = setTimeout(() => setState("idle"), 1500);
    } catch {
      // The words stay up longer: a failure has to be readable, and the text is still on screen.
      setState("failed");
      timer.current = setTimeout(() => setState("idle"), 4000);
    }
  };
  const words = state === "copied" ? "已复制" : state === "failed" ? "复制失败" : label;
  const resolvedTitle =
    state === "copied"
      ? "已复制到剪贴板"
      : state === "failed"
        ? `${title}失败：剪贴板不可用，请选中文字手动复制`
        : title;
  return (
    <button
      type="button"
      className={[className, state === "idle" ? "" : state, iconOnly ? "icon-only" : ""].filter(Boolean).join(" ")}
      onClick={copy}
      title={resolvedTitle}
      aria-label={iconOnly ? resolvedTitle : undefined}
    >
      {children ?? (state === "copied" ? <Check size={12} aria-hidden="true" /> : state === "failed" ? <X size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />)}
      <span className={iconOnly ? "copy-state sr" : "copy-state"} role="status" aria-live="polite">
        {words}
      </span>
    </button>
  );
}

/** A shell command with a copy button. */
export function CopyCommand({ command }: { command: string }) {
  return (
    <CopyButton className="copy" text={command} label="复制" title="复制命令">
      <span className="mono">{command}</span>
    </CopyButton>
  );
}
