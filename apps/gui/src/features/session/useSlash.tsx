// `/` at the very start of a composer: the commands offered above it, filtered as you type
// (matching: lib/slash.ts). Arrows move, Enter or Tab runs, Escape closes — the same keys and
// the same look as `@` (src/mention.tsx). CrossAgents' own commands come first; the second
// group is whatever the agent's CLI brings, which the composer can pass in.

import { Fragment, useEffect, useLayoutEffect, useState, type KeyboardEvent, type RefObject } from "react";
import { matchCommands, type SlashCommand, type SlashGroup } from "../../lib/slash";
import { dedupeGroups } from "../../lib/slashDedupe";
import { isImeEvent } from "../../lib/ime";
import { Icon, InfoTip } from "../../ui";
import { usePlatform } from "../../platform";
import { getVisualViewportBox } from "../../ui/floating";
import menuStyles from "../../ui/MentionMenu.module.css";

/**
 * A command the menu can offer. With `run` it happens on pick (and the input clears); without
 * one, picking writes `/${name} ` into the input so arguments can follow — what the agent's own
 * commands need.
 */
export type SlashEntry = SlashCommand & { run?: () => void; kind?: "command" | "skill" };

export type SlashMenuGroup = Omit<SlashGroup, "commands"> & { commands: SlashEntry[]; note?: { text: string; error?: boolean } };


export const SLASH_MENU_ID = "composer-slash-menu";

/**
 * Wires `/` into a textarea: call `sync` from its onChange and onClick, give `onKeyDown` the
 * first look at keys (true: handled), spread `textarea` onto it for the combobox aria, and
 * render `menu` inside the composer box.
 */
export function useSlash(ref: RefObject<HTMLTextAreaElement | null>, setValue: (v: string) => void, rawGroups: SlashMenuGroup[]) {
  // The text after the slash while the menu is open; undefined: closed.
  const [query, setQuery] = useState<string>();
  const touch = usePlatform().input === "touch";
  const [cursor, setCursor] = useState(0);
  const [detail, setDetail] = useState<string>();
  // Each command once, whatever the drivers report: rows with one key would stack up on re-render.
  const groups = dedupeGroups(rawGroups);

  const sync = () => {
    const el = ref.current;
    if (!el) return;
    // Only a message that is a lone command: a slash mid-sentence is just text.
    const m = /^\/(\S*)$/.exec(el.value);
    if (!m) {
      setDetail(undefined);
      return setQuery(undefined);
    }
    if (m[1] !== query) {
      setCursor(0);
      setDetail(undefined);
    }
    setQuery(m[1]);
  };

  const shown = query === undefined ? [] : groups.flatMap((g) => matchCommands([g], query) as SlashEntry[]);
  const open = query !== undefined && (shown.length > 0 || groups.some((g) => g.note));
  const at = Math.min(cursor, Math.max(0, shown.length - 1));
  const label = (key: string) => groups.find((g) => g.key === key)?.label ?? key;
  const idOf = (c: SlashCommand) => `${SLASH_MENU_ID}-${c.key.replace(/[^\w-]/g, "-")}`;

  useLayoutEffect(() => {
    if (!open) return;
    const fit = () => {
      const menuEl = document.getElementById(SLASH_MENU_ID);
      if (!menuEl) return;
      const vv = getVisualViewportBox();
      const anchorTop = ref.current?.getBoundingClientRect().top ?? vv.offsetTop + vv.height;
      const avail = Math.max(80, Math.floor(anchorTop - vv.offsetTop - 12));
      menuEl.style.maxHeight = `${Math.min(320, Math.floor(vv.height * 0.42), avail)}px`;
    };
    fit();
    const vv = window.visualViewport;
    window.addEventListener("resize", fit);
    vv?.addEventListener("resize", fit);
    vv?.addEventListener("scroll", fit);
    return () => {
      window.removeEventListener("resize", fit);
      vv?.removeEventListener("resize", fit);
      vv?.removeEventListener("scroll", fit);
    };
  }, [open, ref, shown.length]);

  // Keep the active row in view by scrolling the menu alone (scrollIntoView would also scroll the
  // page and the chat behind it). The menu is the item's offsetParent, being position: absolute.
  useEffect(() => {
    if (!open || !shown[at]) return;
    const menuEl = document.getElementById(SLASH_MENU_ID);
    const item = document.getElementById(idOf(shown[at]));
    if (!menuEl || !item) return;
    const top = item.offsetTop;
    const bottom = top + item.offsetHeight;
    if (top < menuEl.scrollTop) menuEl.scrollTop = top;
    else if (bottom > menuEl.scrollTop + menuEl.clientHeight) menuEl.scrollTop = bottom - menuEl.clientHeight;
  }, [open, at, query]);

  const pick = (c: SlashEntry) => {
    if (c.blocked) {
      setDetail(detail === c.key ? undefined : c.key);
      return;
    }
    setDetail(undefined);
    const el = ref.current;
    setQuery(undefined);
    if (c.run) {
      setValue("");
      c.run();
      requestAnimationFrame(() => el?.focus());
      return;
    }
    const next = `/${c.name} `;
    setValue(next);
    requestAnimationFrame(() => {
      el?.focus();
      el?.setSelectionRange(next.length, next.length);
    });
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>): boolean => {
    if (!open || isImeEvent(e)) return false;
    if (!shown.length) {
      if (e.key !== "Escape") return false;
      setQuery(undefined);
      e.preventDefault();
      return true;
    }
    if (e.key === "ArrowDown") setCursor((at + 1) % shown.length);
    else if (e.key === "ArrowUp") setCursor((at - 1 + shown.length) % shown.length);
    else if ((e.key === "Enter" && !e.shiftKey && !e.ctrlKey && !e.metaKey) || e.key === "Tab") pick(shown[at]);
    else if (e.key === "Escape") {
      setQuery(undefined);
      setDetail(undefined);
    } else return false;
    e.preventDefault();
    e.stopPropagation();
    return true;
  };

  const menu = open ? (
    <div className={`menu up left ${menuStyles.mentionMenu} ${menuStyles.slashMenu}`} role="listbox" id={SLASH_MENU_ID} aria-label="指令">
      {shown.map((c, i) => (
        <Fragment key={c.key}>
          {(i === 0 || shown[i - 1].group !== c.group) && <div className="menu-head">{label(c.group)}</div>}
          <button
            type="button"
            role="option"
            id={idOf(c)}
            aria-selected={i === at}
            aria-disabled={c.blocked ? true : undefined}
            title={c.blocked ?? c.title}
            aria-description={c.blocked ?? c.title}
            className={`menu-item ${i === at ? "cursor" : ""} ${c.blocked ? "blocked" : ""}`}
            onMouseEnter={() => setCursor(i)}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => pick(c)}
          >
            <span className="menu-text">
              <span className="menu-label">
                <code className={menuStyles.slashName}>/{c.name}</code>
                {c.kind && <span className={menuStyles.slashKind}>{c.kind === "skill" ? "skill" : "指令"}</span>}
                {!c.kind && <span>{c.title}</span>}
              </span>
              {c.blocked && detail === c.key && <span className="menu-hint" role="status">{c.blocked}</span>}
            </span>
            {c.blocked && <span className="menu-info"><Icon name="info" size={13} /></span>}
            {touch && !c.blocked && c.kind && c.title && <InfoTip text={c.title} focusable={false} />}
          </button>
        </Fragment>
      ))}
      {groups.map((g) => g.note && (
        <div key={`${g.key}-note`} className={menuStyles.slashNote}>
          <span>{g.label}</span>
          {g.note.error ? <span role="alert">{g.note.text}</span> : <InfoTip text={g.note.text} />}
        </div>
      ))}
    </div>
  ) : null;

  // combobox on the textarea, listbox above it: the active row is named, not focused.
  const textarea = {
    role: "combobox",
    "aria-expanded": open,
    "aria-controls": open ? SLASH_MENU_ID : undefined,
    "aria-activedescendant": open && shown.length ? idOf(shown[at]) : undefined,
    "aria-autocomplete": "list" as const,
  };

  return { sync, onKeyDown, menu, textarea };
}
