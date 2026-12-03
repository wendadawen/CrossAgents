// `@` in a composer: name who should help, a teammate (`@Iris`) or a model to recruit an agent
// on (`@claude-haiku-4-5`). Typing `@` opens a menu above the composer; arrows move, Enter or
// Tab picks, Escape closes. The pick is plain text in the message; the agent's guide says what
// `@` means (crates/orchestrator/src/protocol.rs).

import { Fragment, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import type { Agent } from "@bindings/Agent";
import type { PluginInfo } from "@bindings/PluginInfo";
import { Avatar } from "./Avatar";
import { Icon, VendorMark } from ".";
import { agentModel } from "../lib/brands";
import { displayName } from "../lib/text";
import { prettyModel, vendorLabel } from "../lib/models";
import { cursorMode, reasoningModels, usesVariantReasoning } from "../lib/reasoning";
import { unusableOf } from "../lib/unusable";
import { isImeEvent } from "../lib/ime";
import { getVisualViewportBox } from "./floating";
import styles from "./MentionMenu.module.css";

export type Mention = { key: string; token: string; search: string; label: ReactNode; metadata?: string; icon?: ReactNode; group: string; /** Why this machine cannot hand work to it: greyed out, unselectable. */ unusable?: string };

/** Teammates first (by name), then every model a login offers (by id; Cursor's bases). */
export function mentionsFor(agents: Agent[], plugins: PluginInfo[]): Mention[] {
  const mates = agents.map(
    (a): Mention => ({
      key: `a/${a.id}`,
      token: a.name,
      search: `${a.name} ${displayName(a)} ${a.model ?? ""}`.toLowerCase(),
      label: displayName(a),
      metadata: agentModel(a),
      icon: <Avatar agent={a} size={16} />,
      group: "协作者",
      unusable: unusableOf(a),
    }),
  );
  const seen = new Set<string>();
  const models = plugins.flatMap((p) =>
    // Cursor hides its mode in the ID: one row per base model, the token still a real variant.
    reasoningModels(p.name, p.models)
      .filter((m) => !seen.has(m) && !!seen.add(m))
      .map((m): Mention => {
        const base = usesVariantReasoning(p.name) ? cursorMode(m).base : m;
        return {
          key: `m/${p.name}/${m}`,
          token: m,
          search: `${m} ${prettyModel(base)} ${vendorLabel(p.name)}`.toLowerCase(),
          label: `${vendorLabel(p.name)} ${prettyModel(base)}`,
          metadata: m,
          icon: <VendorMark plugin={p.name} size={14} />,
          group: "加进团队",
        };
      }),
  );
  return [...mates, ...models];
}

/** Rows the menu shows at most. */
const SHOWN = 10;

/**
 * Wires `@` into a textarea: call `sync` from its onChange and onClick, give `onKeyDown` the
 * first look at keys (true: handled), and render `menu` inside the composer box.
 */
export function useMention(ref: RefObject<HTMLTextAreaElement | null>, setValue: (v: string) => void, candidates: Mention[]) {
  const [at, setAt] = useState<{ start: number; query: string }>();
  const [cursor, setCursor] = useState(-1);
  const [detail, setDetail] = useState<string>();
  const menuRef = useRef<HTMLDivElement>(null);

  const sync = () => {
    const el = ref.current;
    if (!el) return;
    const pos = el.selectionStart ?? el.value.length;
    const m = /(^|\s)@([^\s@]*)$/.exec(el.value.slice(0, pos));
    if (!m) {
      setDetail(undefined);
      return setAt(undefined);
    }
    const start = pos - m[2].length - 1;
    if (at?.start !== start || at.query !== m[2]) {
      setCursor(-1);
      setDetail(undefined);
    }
    setAt({ start, query: m[2] });
  };

  const q = at?.query.toLowerCase() ?? "";
  const shown = at ? candidates.filter((c) => !q || c.search.includes(q) || c.token.toLowerCase().includes(q)).slice(0, SHOWN) : [];
  const open = !!at && shown.length > 0;

  useLayoutEffect(() => {
    if (!open) return;
    const fit = () => {
      const el = menuRef.current;
      if (!el) return;
      const vv = getVisualViewportBox();
      const anchorTop = ref.current?.getBoundingClientRect().top ?? vv.offsetTop + vv.height;
      const avail = Math.max(80, Math.floor(anchorTop - vv.offsetTop - 12));
      el.style.maxHeight = `${Math.min(320, Math.floor(vv.height * 0.42), avail)}px`;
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

  const pick = (c: Mention) => {
    if (c.unusable) {
      setDetail(detail === c.key ? undefined : c.key);
      return;
    }
    setDetail(undefined);
    const el = ref.current;
    if (!el || !at) return;
    const end = at.start + 1 + at.query.length;
    const before = el.value.slice(0, at.start) + "@" + c.token + " ";
    const next = before + el.value.slice(end).replace(/^ /, "");
    setValue(next);
    setAt(undefined);
    requestAnimationFrame(() => {
      el.focus();
      el.setSelectionRange(before.length, before.length);
    });
  };

  const step = (from: number, delta: number) => (from + delta + shown.length) % shown.length;
  const active = shown[cursor] ? cursor : Math.max(0, shown.findIndex((c) => !c.unusable));

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>): boolean => {
    if (!open || isImeEvent(e)) return false;
    if (e.key === "ArrowDown") setCursor(step(active, 1));
    else if (e.key === "ArrowUp") setCursor(step(active, -1));
    else if ((e.key === "Enter" && !e.shiftKey && !e.ctrlKey && !e.metaKey) || e.key === "Tab") pick(shown[active]);
    else if (e.key === "Escape") {
      setAt(undefined);
      setDetail(undefined);
    } else return false;
    e.preventDefault();
    e.stopPropagation();
    return true;
  };

  const menu = open ? (
    <div ref={menuRef} className={`menu up left mention-menu ${styles.mentionMenu}`} role="listbox" aria-label="点名协作者或模型">
      {shown.map((c, i) => (
        <Fragment key={c.key}>
          {(i === 0 || shown[i - 1].group !== c.group) && <div className="menu-head">{c.group}</div>}
          <button
            type="button"
            role="option"
            aria-selected={i === active}
            aria-disabled={c.unusable ? true : undefined}
            title={c.unusable}
            aria-description={c.unusable}
            className={`menu-item ${i === active ? "cursor" : ""} ${c.unusable ? "disabled" : ""}`}
            onMouseEnter={() => setCursor(i)}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => pick(c)}
          >
            {c.icon && <span className="menu-icon">{c.icon}</span>}
            <span className="menu-text">
              <span className="menu-label">{c.label}</span>
              {c.metadata && <span className="menu-metadata">{c.metadata}</span>}
              {c.unusable && detail === c.key && <span className="menu-hint" role="status">{c.unusable}</span>}
            </span>
            {c.unusable && <span className="menu-info"><Icon name="info" size={13} /></span>}
          </button>
        </Fragment>
      ))}
    </div>
  ) : null;

  return { sync, onKeyDown, menu };
}
