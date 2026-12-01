import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { createPortal } from "react-dom";
import { getVisualViewportBox, placeFloating } from "./floating.ts";
import styles from "./Menu.module.css";

export type MenuItem =
  | { kind?: "item"; label: string; onSelect: () => void; danger?: boolean; disabled?: boolean }
  | { kind: "separator" };

export type MenuProps = {
  /** The button that opened the menu; the layer sits next to it and focus returns to it. */
  anchorRef: RefObject<HTMLElement | null>;
  items: MenuItem[];
  onClose: () => void;
  /** Which edge of the anchor the layer lines up with. */
  align?: "start" | "end";
};

/** A pop-up list under (or over) its anchor. Render it only while it is open. */
export function Menu({ anchorRef, items, onClose, align = "end" }: MenuProps) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ top: number; left: number; maxWidth: number; maxHeight: number } | null>(null);

  useLayoutEffect(() => {
    const menu = ref.current;
    const anchor = anchorRef.current;
    if (!menu || !anchor) return;
    const a = anchor.getBoundingClientRect();
    const m = menu.getBoundingClientRect();
    const p = placeFloating(
      { top: a.top, left: a.left, width: a.width, height: a.height },
      { width: m.width, height: m.height },
      getVisualViewportBox(),
      { align },
    );
    setPos({ top: p.top, left: p.left, maxWidth: p.maxWidth, maxHeight: p.maxHeight });
  }, [anchorRef, align, items.length]);

  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  useEffect(() => {
    ref.current?.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  }, []);
  useEffect(() => {
    const away = (e: PointerEvent) => {
      const target = e.target as Node;
      if (ref.current?.contains(target) || anchorRef.current?.contains(target)) return;
      onCloseRef.current();
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [anchorRef]);

  const close = (refocus: boolean) => {
    onClose();
    const anchor = anchorRef.current;
    if (refocus) (anchor?.matches("button, [tabindex]") ? anchor : anchor?.querySelector<HTMLElement>("button"))?.focus();
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const buttons = Array.from(ref.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? []);
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const go = (i: number) => {
      e.preventDefault();
      buttons[(i + buttons.length) % buttons.length]?.focus();
    };
    if (e.key === "ArrowDown") go(at + 1);
    else if (e.key === "ArrowUp") go(at < 0 ? -1 : at - 1);
    else if (e.key === "Home") go(0);
    else if (e.key === "End") go(-1);
    else if (e.key === "Escape") {
      e.preventDefault();
      close(true);
    } else if (e.key === "Tab") close(false);
  };

  return createPortal(
    <div
      ref={ref}
      className={styles.pop}
      role="menu"
      style={
        pos
          ? { top: pos.top, left: pos.left, maxWidth: pos.maxWidth, maxHeight: pos.maxHeight }
          : { top: 0, left: 0, visibility: "hidden" }
      }
      onKeyDown={onKeyDown}
    >
      {items.map((item, i) =>
        item.kind === "separator" ? (
          <hr key={i} className={styles.sep} role="separator" />
        ) : (
          <button
            key={i}
            type="button"
            role="menuitem"
            className={`${styles.item} ${item.danger ? styles.danger : ""}`}
            disabled={item.disabled}
            onClick={() => {
              close(true);
              item.onSelect();
            }}
          >
            {item.label}
          </button>
        ),
      )}
    </div>,
    document.body,
  );
}
