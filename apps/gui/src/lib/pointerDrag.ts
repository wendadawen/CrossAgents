/** Starts a window-level pointer drag with `pointercancel` and unmount cleanup. */
export function startWindowPointerDrag(
  onMove: (ev: PointerEvent) => void,
  onEnd?: () => void,
): () => void {
  let active = true;
  document.body.classList.add("col-resizing");
  const stop = () => {
    if (!active) return;
    active = false;
    document.body.classList.remove("col-resizing");
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", stop);
    window.removeEventListener("pointercancel", stop);
    onEnd?.();
  };
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", stop);
  window.addEventListener("pointercancel", stop);
  return stop;
}
