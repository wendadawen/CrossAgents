import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import { MoreHorizontal } from "lucide-react";
import { isImeEvent } from "../lib/ime";
import { filterMenu } from "../lib/menuSearch";
import { usePlatform } from "../platform";
import { AdaptiveSheet } from "./AdaptiveSheet";
import { Icon } from "./Marks";
import { InfoTip } from "./InfoTip";
import { useFloatingMenu } from "./useFloatingMenu";
import styles from "./Menu.module.css";

type MenuActionItem = {
  kind?: "item";
  key?: string;
  label: ReactNode;
  /** Facts needed to distinguish options, such as a model ID or path. */
  metadata?: { text: string; direction?: "ltr" };
  /** Visible only with desktop keyboard interaction. */
  shortcut?: string;
  /** A disabled action can reveal this on demand without executing. */
  disabledReason?: string;
  searchText?: string;
  icon?: ReactNode;
  on?: boolean;
  danger?: boolean;
  armed?: boolean;
  disabled?: boolean;
  confirm?: string;
  href?: string;
  /** Optional explanation; never part of the default row text. */
  tip?: string;
  dataItem?: string;
  starred?: boolean;
  onToggleStar?: () => void;
  keepOpen?: boolean;
  onSelect?: () => void;
  onPick?: () => void;
};

export type MenuItem =
  | MenuActionItem
  | { kind: "separator"; key?: string }
  | { kind: "header"; key?: string; label: ReactNode };

export type MoreItem = Pick<MenuActionItem, "label" | "icon" | "href" | "danger" | "disabled" | "disabledReason" | "tip" | "confirm" | "onPick"> & { key: string };

export type MenuProps = {
  /** The button that opened the menu; the layer sits next to it and focus returns to it. */
  anchorRef: RefObject<HTMLElement | null>;
  items: MenuItem[];
  onClose: () => void;
  /** Which edge of the anchor the layer lines up with. */
  align?: "start" | "end";
  /** Preferred vertical side when room permits. */
  prefer?: "below" | "above";
  /** Sheet title on narrow screens. */
  title?: ReactNode;
  /** Accessible label for the menu container. */
  label?: string;
};

function MenuText({ item, label, showReason }: { item: MenuActionItem; label: ReactNode; showReason: boolean }) {
  return (
    <span className="menu-text">
      <span className="menu-label">{label}</span>
      {item.metadata && <span className={`menu-metadata ${item.metadata.direction ?? ""}`}>{item.metadata.text}</span>}
      {item.disabledReason && showReason && <span className="menu-hint" role="status">{item.disabledReason}</span>}
    </span>
  );
}

function MenuRows({ items, onDone, showShortcut, touch, detail, setDetail }: {
  items: MenuItem[];
  onDone: (refocus: boolean) => void;
  showShortcut: boolean;
  touch: boolean;
  detail: string | undefined;
  setDetail: (key: string | undefined) => void;
}) {
  const [armed, setArmed] = useState<string>();
  return (
    <>
      {items.map((item, i) => {
        if (item.kind === "separator") return <hr key={item.key ?? i} className={styles.sep} role="separator" />;
        if (item.kind === "header") return <div key={item.key ?? i} className={styles.head}>{item.label}</div>;
        const itemKey = item.key ?? String(i);
        const label = armed === itemKey && item.confirm ? item.confirm : item.label;
        const isDanger = item.danger || armed === itemKey || item.armed;
        const cls = `${styles.item} ${isDanger ? styles.danger : ""} ${armed === itemKey || item.armed ? styles.armed : ""} ${item.disabled ? styles.itemOff : ""}`.trim();
        const body = (
          <>
            {item.icon !== undefined && <span className={styles.icon}>{item.icon}</span>}
            <MenuText item={item} label={label} showReason={detail === itemKey} />
            {showShortcut && item.shortcut && <kbd className={styles.shortcut}>{item.shortcut}</kbd>}
            {touch && !item.disabled && item.tip && <InfoTip text={item.tip} focusable={false} />}
            {item.disabledReason && <span className="menu-info"><Icon name="info" size={13} /></span>}
          </>
        );
        if (item.href && !item.disabled) {
          return (
            <a key={itemKey} role="menuitem" className={cls} href={item.href} target="_blank" rel="noreferrer" title={item.tip ?? item.metadata?.text} aria-description={item.tip} onClick={() => onDone(false)}>
              {body}
            </a>
          );
        }
        return (
          <button
            key={itemKey}
            type="button"
            role="menuitem"
            data-item={item.dataItem}
            className={cls}
            disabled={item.disabled && !item.disabledReason}
            aria-disabled={item.disabled || undefined}
            aria-description={item.disabledReason ?? item.tip}
            title={item.disabledReason ?? item.tip ?? item.metadata?.text}
            onClick={() => {
              if (item.disabled) {
                if (item.disabledReason) setDetail(detail === itemKey ? undefined : itemKey);
                return;
              }
              if (item.confirm && armed !== itemKey) {
                setArmed(itemKey);
                return;
              }
              const run = item.onSelect ?? item.onPick;
              if (!item.keepOpen) onDone(true);
              run?.();
            }}
          >
            {body}
          </button>
        );
      })}
    </>
  );
}

/** Unified floating popover (desktop) / bottom sheet (narrow/touch). Render only while open. */
export function Menu({
  anchorRef,
  items,
  onClose,
  align = "end",
  prefer = "below",
  title,
  label,
}: MenuProps) {
  const { layout, input } = usePlatform();
  const [detail, setDetail] = useState<string>();
  const showShortcut = layout !== "narrow" && input !== "touch";
  const useSheet = layout === "narrow" || input === "touch";
  const ref = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const close = useCallback(
    (refocus: boolean) => {
      onCloseRef.current();
      const anchor = anchorRef.current;
      if (refocus) (anchor?.matches("button, [tabindex]") ? anchor : anchor?.querySelector<HTMLElement>("button"))?.focus();
    },
    [anchorRef],
  );

  const place = useFloatingMenu({
    open: !useSheet,
    anchorRef,
    menuRef: ref,
    align,
    prefer,
    onClose: () => close(false),
    onAfterOpen: () => ref.current?.querySelector<HTMLElement>('[role="menuitem"]:not(:disabled)')?.focus(),
    layoutKey: items.length + (detail ? 1 : 0),
  });

  const onKeyDown = (e: KeyboardEvent) => {
    const buttons = Array.from(ref.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not(:disabled)') ?? []);
    const at = buttons.indexOf(document.activeElement as HTMLElement);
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
      e.stopPropagation();
      close(true);
    } else if (e.key === "Tab") {
      close(false);
    }
  };

  if (useSheet) {
    return (
      <AdaptiveSheet open title={title ?? label ?? "操作"} onClose={() => close(false)} className="ca-row-sheet" variant="actions">
        <div ref={ref} className={styles.sheetList} role="menu" aria-label={label} onKeyDown={onKeyDown}>
          <MenuRows items={items} onDone={close} showShortcut={showShortcut} touch={input === "touch"} detail={detail} setDetail={setDetail} />
        </div>
      </AdaptiveSheet>
    );
  }

  const menuStyle: CSSProperties = place
    ? { top: place.top, left: place.left, bottom: "auto", maxWidth: place.maxWidth, maxHeight: place.maxHeight }
    : { top: 0, left: 0, bottom: "auto", visibility: "hidden" };

  return createPortal(
    <div ref={ref} className={`menu ${styles.pop}`} role="menu" aria-label={label} style={menuStyle} onKeyDown={onKeyDown}>
      <MenuRows items={items} onDone={close} showShortcut={showShortcut} touch={input === "touch"} detail={detail} setDetail={setDetail} />
    </div>,
    document.body,
  );
}

/** The 「⋯」 action menu button backed by unified `Menu` (popover on desktop, sheet on narrow/touch). */
export function MoreMenu({ items, title, label = "更多操作" }: { items: MoreItem[]; title: ReactNode; label?: string }) {
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  if (!items.length) return null;
  return (
    <>
      <button
        ref={button}
        type="button"
        className={`ghost icon small ca-more-btn${open ? " open" : ""}`}
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <MoreHorizontal size={16} aria-hidden="true" />
      </button>
      {open && <Menu anchorRef={button} items={items} onClose={() => setOpen(false)} align="end" title={title} label={label} />}
    </>
  );
}

export type ChipMenuProps = {
  icon?: ReactNode;
  label: ReactNode;
  title: string;
  items: MenuItem[];
  align?: "left" | "right";
  up?: boolean;
  className?: string;
  menuClassName?: string;
  searchable?: boolean;
  searchPlaceholder?: string;
  emptyText?: string;
  footer?: ReactNode;
  openSignal?: number;
  variant?: "icon-only";
};

type SearchableItem = Extract<MenuItem, { kind?: "item" }> & { kind: "item"; key: string };
type SearchableHeader = Extract<MenuItem, { kind: "header" }> & { key: string };
type SearchableEntry = SearchableItem | SearchableHeader;

/** Chip-triggered searchable listbox menu backed by shared floating positioning. */
export function ChipMenu({
  icon,
  label,
  title,
  items,
  align = "left",
  up,
  className,
  menuClassName,
  searchable,
  searchPlaceholder = "搜索模型、平台、账号…",
  emptyText = "没有匹配项",
  footer,
  openSignal,
  variant,
}: ChipMenuProps) {
  const [open, setOpen] = useState(false);
  const [cursor, setCursor] = useState(-1);
  const [query, setQuery] = useState("");
  const [detail, setDetail] = useState<string>();
  const ref = useRef<HTMLDivElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const listId = useId();
  const { input, layout } = usePlatform();
  const touch = input === "touch";
  const showShortcut = !touch && layout !== "narrow";

  const normalized: SearchableEntry[] = items
    .filter((i): i is Exclude<MenuItem, { kind: "separator" }> => i.kind !== "separator")
    .map((i, idx): SearchableEntry => (i.kind === "header" ? { ...i, key: i.key ?? String(idx) } : { ...i, kind: "item", key: i.key ?? String(idx) }));
  const visible = filterMenu(normalized, searchable ? query : "");
  const picks = visible.filter((i): i is SearchableItem => i.kind === "item");
  const firstEnabled = picks.findIndex((i) => !i.disabled);
  const activeCursor = cursor >= 0 && cursor < picks.length ? cursor : firstEnabled >= 0 ? firstEnabled : picks.findIndex((i) => !!i.disabledReason);

  const place = useFloatingMenu({
    open,
    anchorRef: ref,
    menuRef: menu,
    align: align === "right" ? "end" : "start",
    prefer: up ? "above" : "below",
    maxHeightCap: 360,
    onClose: () => setOpen(false),
    onAfterOpen: () => {
      if (!touch) menu.current?.querySelector<HTMLInputElement>(".menu-search")?.focus();
    },
    layoutKey: visible.length + query.length + (detail ? 1 : 0),
  });

  useEffect(() => {
    if (!open) return;
    menu.current?.querySelector<HTMLElement>(".menu-item.cursor")?.scrollIntoView({ block: "nearest" });
  }, [open, activeCursor, query]);

  const show = useCallback(() => {
    setQuery("");
    setDetail(undefined);
    const all = normalized.filter((i): i is SearchableItem => i.kind === "item");
    const on = all.findIndex((i) => i.on && !i.disabled);
    setCursor(on >= 0 ? on : all.findIndex((i) => !i.disabled));
    setOpen(true);
  }, [normalized]);

  const lastSignal = useRef(openSignal ?? 0);
  useEffect(() => {
    if (openSignal && openSignal !== lastSignal.current) {
      lastSignal.current = openSignal;
      show();
    }
  }, [openSignal, show]);

  const step = (from: number, delta: number) => {
    for (let n = 1; n <= picks.length; n++) {
      const i = (from + delta * n + picks.length * 2) % picks.length;
      if (!picks[i]?.disabled || picks[i]?.disabledReason) return i;
    }
    return from;
  };
  const pick = (i: number) => {
    const item = picks[i];
    if (!item) return;
    if (item.disabled) {
      if (item.disabledReason) setDetail(detail === item.key ? undefined : item.key);
      return;
    }
    (item.onSelect ?? item.onPick)?.();
    if (!item.keepOpen) {
      setOpen(false);
      trigger.current?.focus();
    }
  };

  const style: CSSProperties = place
    ? { position: "fixed", top: place.top, left: place.left, right: "auto", bottom: "auto", maxWidth: place.maxWidth, maxHeight: Math.min(place.maxHeight, 360) }
    : { position: "fixed", top: 0, left: 0, visibility: "hidden" };

  return (
    <div
      className={`chip-menu ${className ?? ""}`.trim()}
      ref={ref}
      onKeyDown={(e) => {
        if (isImeEvent(e)) return;
        if (!open) {
          if (e.key === "ArrowDown" || e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            show();
          }
          return;
        }
        if (e.key === "Escape") {
          setOpen(false);
          trigger.current?.focus();
        } else if (e.key === "ArrowDown") setCursor(step(activeCursor, 1));
        else if (e.key === "ArrowUp") setCursor(step(activeCursor, -1));
        else if (e.key === "Enter") pick(activeCursor);
        else return;
        e.preventDefault();
      }}
    >
      <button
        ref={trigger}
        type="button"
        className={variant === "icon-only" ? `${styles.iconOnly} ${open ? styles.iconOpen : ""}` : `chip-pick ${open ? "open" : ""}`}
        onClick={() => (open ? setOpen(false) : show())}
        title={title}
        aria-label={variant === "icon-only" ? title : undefined}
        aria-haspopup="listbox"
        aria-controls={open ? listId : undefined}
        aria-expanded={open}
      >
        {icon}
        {variant !== "icon-only" && <>
          <span className="chip-label">{label}</span>
          <Icon name="chevron" size={12} />
        </>}
      </button>
      {open &&
        createPortal(
          <div ref={menu} className={`menu pop ${place?.side === "above" ? "up" : ""} ${menuClassName ?? ""}`.trim()} style={style}>
            {searchable && (
              <input
                className="menu-search"
                role="combobox"
                aria-expanded={open}
                aria-controls={listId}
                aria-activedescendant={activeCursor >= 0 ? `${listId}-${activeCursor}` : undefined}
                aria-label={searchPlaceholder}
                placeholder={searchPlaceholder}
                value={query}
                autoFocus={!touch}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setCursor(-1);
                  setDetail(undefined);
                }}
              />
            )}
            <div id={listId} className="menu-options" role="listbox" aria-label={title}>
              {picks.length === 0 && (
                <div className="menu-head" role="status">
                  {emptyText}
                </div>
              )}
              {visible.map((item) => {
                if (item.kind === "header") return <div key={item.key} className="menu-head">{item.label}</div>;
                const i = picks.indexOf(item);
                return (
                  <div
                    key={item.key}
                    id={`${listId}-${i}`}
                    role="option"
                    aria-selected={!!item.on}
                    aria-disabled={item.disabled || undefined}
                    aria-description={item.disabledReason ?? item.tip}
                    title={item.disabledReason ?? item.tip ?? item.metadata?.text}
                    className={`menu-item ${i === activeCursor ? "cursor" : ""} ${item.disabled ? "disabled" : ""}`}
                    onMouseEnter={() => (!item.disabled || item.disabledReason) && setCursor(i)}
                    onClick={() => pick(i)}
                  >
                    {item.icon && <span className="menu-icon">{item.icon}</span>}
                    <MenuText item={item} label={item.label} showReason={detail === item.key} />
                    {showShortcut && item.shortcut && <kbd className={styles.shortcut}>{item.shortcut}</kbd>}
                    {touch && !item.disabled && item.tip && <InfoTip text={item.tip} focusable={false} />}
                    {item.disabledReason && <span className="menu-info"><Icon name="info" size={13} /></span>}
                    {item.onToggleStar && (
                      <button
                        type="button"
                        className={`menu-star ${item.starred ? "on" : ""}`}
                        title={item.starred ? "取消常用置顶" : "标为常用（置顶）"}
                        aria-label={item.starred ? "取消常用置顶" : "标为常用（置顶）"}
                        onClick={(e) => {
                          e.stopPropagation();
                          item.onToggleStar?.();
                        }}
                      >
                        {item.starred ? "★" : "☆"}
                      </button>
                    )}
                    {item.on && <Icon name="check" size={14} />}
                  </div>
                );
              })}
            </div>
            {footer && <div className="menu-footer">{footer}</div>}
          </div>,
          document.body,
        )}
    </div>
  );
}
