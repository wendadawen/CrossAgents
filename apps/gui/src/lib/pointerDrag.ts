/** Starts a window-level pointer drag with `pointercancel` and unmount cleanup. */
export function startWindowPointerDrag(
  onMove: (ev: PointerEvent) => void,
  onEnd?: (cancelled: boolean) => void,
  bodyClass = "col-resizing",
): () => void {
  let active = true;
  document.body.classList.add(bodyClass);
  const stop = (cancelled: boolean) => {
    if (!active) return;
    active = false;
    document.body.classList.remove(bodyClass);
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onCancel);
    onEnd?.(cancelled);
  };
  const onUp = () => stop(false);
  const onCancel = () => stop(true);
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onCancel);
  return () => stop(true);
}
