// The 「⋯」 button that holds a card's less-used actions: a small popover under the button on a
// desktop, a bottom sheet on a phone or a touch screen. Items are one line each. An item with
// `confirm` asks a second press in place ("再点一次移除") before it runs.

import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { MoreHorizontal } from "lucide-react";
import { placeMenu, type MenuPlace } from "../menu";
import { AdaptiveSheet } from "../shell/AdaptiveSheet";
import { isTouchPrimary } from "../lib/useInputMode";
import { useBackHandler } from "../lib/useBackHandler";

export type MoreItem = {
  key: string;
  label: ReactNode;
  /** Opens a page instead of running something. */
  href?: string;
  danger?: boolean;
  disabled?: boolean;
  /** Second press label: the first press only arms the item. */
  confirm?: string;
  onPick?: () => void;
};

function narrowScreen(): boolean {
  return isTouchPrimary() || (typeof matchMedia !== "undefined" && matchMedia("(max-width: 759px)").matches);
}

function Items({ items, close }: { items: MoreItem[]; close: () => void }) {
  const [armed, setArmed] = useState<string>();
  return (
    <>
      {items.map((item) => {
        const cls = `ca-row-menu-item${item.danger ? " danger" : ""}${item.disabled ? " off" : ""}`;
        const label = armed === item.key && item.confirm ? item.confirm : item.label;
        if (item.href) {
          return (
            <a key={item.key} role="menuitem" className={cls} href={item.href} target="_blank" rel="noreferrer" onClick={close}>
              <span className="ca-row-menu-label">{label}</span>
            </a>
          );
        }
        return (
          <button
            key={item.key}
            type="button"
            role="menuitem"
            className={cls}
            aria-disabled={item.disabled || undefined}
            onClick={() => {
              if (item.disabled) return;
              if (item.confirm && armed !== item.key) {
                setArmed(item.key);
                return;
              }
              close();
              item.onPick?.();
            }}
          >
            <span className="ca-row-menu-label">{label}</span>
          </button>
        );
      })}
    </>
  );
}

function Popover({ anchor, items, label, close }: { anchor: HTMLElement; items: MoreItem[]; label: string; close: () => void }) {
  const el = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<MenuPlace | null>(null);
  useLayoutEffect(() => {
    const menu = el.current;
    if (!menu) return;
    const r = anchor.getBoundingClientRect();
    setPlace(placeMenu(r, { width: menu.offsetWidth, height: menu.scrollHeight }, { width: window.innerWidth, height: window.innerHeight }, { align: "right" }));
  }, [anchor, items.length]);
  useBackHandler(true, close);
  useEffect(() => {
    const away = (e: MouseEvent) => {
      const t = e.target as Node;
      if (!el.current?.contains(t) && !anchor.contains(t)) close();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("mousedown", away);
    window.addEventListener("keydown", key);
    window.addEventListener("resize", close);
    window.addEventListener("scroll", close, true);
    return () => {
      window.removeEventListener("mousedown", away);
      window.removeEventListener("keydown", key);
      window.removeEventListener("resize", close);
      window.removeEventListener("scroll", close, true);
    };
  }, [anchor, close]);
  const style: CSSProperties = place
    ? { top: place.top ?? "auto", bottom: place.bottom ?? "auto", left: place.left, maxHeight: place.maxHeight }
    : { top: 0, left: 0, visibility: "hidden" };
  return createPortal(
    <div ref={el} className="ca-row-menu ca-more-menu" role="menu" aria-label={label} style={style}>
      <Items items={items} close={close} />
    </div>,
    document.body,
  );
}

/** `title` heads the bottom sheet on a phone (the card's name); `label` names the button. */
export function MoreMenu({ items, title, label = "更多操作" }: { items: MoreItem[]; title: ReactNode; label?: string }) {
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState<"pop" | "sheet">();
  const close = () => setOpen(undefined);
  if (!items.length) return null;
  return (
    <>
      <button
        ref={button}
        type="button"
        className={`ghost icon small ca-more-btn${open ? " open" : ""}`}
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={!!open}
        onClick={() => setOpen(open ? undefined : narrowScreen() ? "sheet" : "pop")}
      >
        <MoreHorizontal size={16} aria-hidden="true" />
      </button>
      {open === "pop" && button.current && <Popover anchor={button.current} items={items} label={label} close={close} />}
      {open === "sheet" && (
        <AdaptiveSheet open title={title} onClose={close} className="ca-row-sheet">
          <div className="ca-row-sheet-list" role="menu" aria-label={label}>
            <Items items={items} close={close} />
          </div>
        </AdaptiveSheet>
      )}
    </>
  );
}
