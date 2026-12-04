import { useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useAutoFocus } from "../platform/input.ts";
import { errorText } from "./apiClient.ts";
import { isImeEvent } from "./ime.ts";
import { sessionTitleChange, type SessionTitle } from "./sessionTitle.ts";

export function WorkTitleEditor({
  title,
  onSave,
  onClose,
  label,
  placement = "primary",
  maxLength,
}: {
  title: SessionTitle;
  /** Called once with the trimmed changed title; a rejected save leaves the editor open for retry. */
  onSave: (title: string) => Promise<unknown>;
  /** Closes the editor after a successful save, no-op or cancellation. */
  onClose: () => void;
  label: string;
  placement?: "primary" | "secondary" | "list";
  maxLength?: number;
}) {
  const initialTitle = useRef(title);
  const [draft, setDraft] = useState(title.value);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string>();
  const canAutoFocus = useAutoFocus();
  // Enter, Escape and blur can arrive together. Only a rejected save can reopen the attempt.
  const done = useRef(false);
  const rejected = useRef(false);
  const finish = async (save: boolean, text: string) => {
    if (done.current) return;
    done.current = true;
    const next = save ? sessionTitleChange(initialTitle.current, text) : undefined;
    if (next === undefined) {
      onClose();
      return;
    }
    setPending(true);
    setError(undefined);
    try {
      await onSave(next);
    } catch (err) {
      setError(errorText(err));
      setPending(false);
      rejected.current = true;
      done.current = false;
      return;
    }
    onClose();
  };
  // Describe editing shortcuts without a focus-triggered tooltip over adjacent header rows.
  return (
    <>
      <input
        className={`title-editor title-editor-${placement}`}
        aria-label={label}
        aria-invalid={error ? true : undefined}
        aria-description={error ?? "Enter 保存 · Esc 取消"}
        aria-keyshortcuts="Enter Escape"
        aria-busy={pending || undefined}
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
