import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useAutoFocus } from "../platform/input.ts";
import { isImeEvent } from "./ime.ts";
import { workTitleChange } from "./workTitle.ts";

export { WORK_RENAMED_TOAST } from "./workTitle.ts";

export function WorkTitleEditor({
  value,
  onSave,
  onCancel,
  label,
  placement = "primary",
  maxLength,
}: {
  value: string;
  /** Called once with the trimmed changed title; a rejected save leaves the editor open for retry. */
  onSave: (title: string) => void | Promise<unknown>;
  onCancel: () => void;
  label: string;
  placement?: "primary" | "secondary" | "list";
  maxLength?: number;
}) {
  const [draft, setDraft] = useState(value);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const canAutoFocus = useAutoFocus();
  // Enter, Escape and blur can arrive together. Only a rejected save can reopen the attempt.
  const done = useRef(false);
  const rejected = useRef(false);
  const finish = async (save: boolean, text: string) => {
    if (done.current) return;
    done.current = true;
    const next = save ? workTitleChange(text, value) : undefined;
    if (!next) {
      onCancel();
      return;
    }
    setPending(true);
    setError(undefined);
    try {
      await Promise.resolve().then(() => onSave(next));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setPending(false);
      rejected.current = true;
      done.current = false;
    }
  };
  return (
    <>
      <input
        className={`title-editor title-editor-${placement}`}
        aria-label={label}
        aria-invalid={error ? true : undefined}
        aria-description={error}
        aria-busy={pending || undefined}
        title={error ?? "Enter 保存 · Esc 取消"}
        value={draft}
        maxLength={maxLength}
        readOnly={pending}
        autoFocus={canAutoFocus}
        enterKeyHint="done"
        onChange={(e) => {
          setDraft(e.target.value);
          setError(undefined);
          rejected.current = false;
        }}
        onKeyDown={(e) => {
          if (isImeEvent(e)) return;
          if (e.key === "Enter" || e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            if (!e.repeat) void finish(e.key === "Enter", e.currentTarget.value);
          }
        }}
        onBlur={(e) => {
          // After a rejection, a trailing blur must not resubmit the same failed draft. Editing
          // again or explicitly pressing Enter can retry it.
          if (!rejected.current) void finish(true, e.currentTarget.value);
        }}
        onClick={(e) => e.stopPropagation()}
      />
      {error && createPortal(<div className="title-editor-error" role="alert">{error}</div>, document.body)}
    </>
  );
}
