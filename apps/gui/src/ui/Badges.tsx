import { useEffect, useRef, useState, type ReactNode } from "react";
import { InfoTip } from "./InfoTip";
import { statusLabel, type Tone } from "../lib/status";
import rw from "./RunWidgets.module.css";

export function Dot({ tone, title }: { tone: Tone; title?: string }) {
  return <span className={`dot ${tone.color} ${tone.live ? "pulse" : ""}`} title={title} />;
}

export function StatusChip({ status, tone }: { status: string; tone: Tone }) {
  const cls = tone.color === "off" || !tone.color ? "" : tone.color;
  return (
    <span className={`chip ${cls}`}>
      <Dot tone={tone} />
      {statusLabel(status)}
    </span>
  );
}

export function ErrorBox({ error }: { error?: string }) {
  return error ? <div className="error">{error}</div> : null;
}

export function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <label
      className="field"
      onClick={(e) => {
        if (e.target instanceof HTMLElement && e.target.closest(".info-tip")) {
          e.preventDefault();
        }
      }}
    >
      <span className="field-label">
        {label}
        {hint && <InfoTip text={hint} />}
      </span>
      {children}
    </label>
  );
}

/** Setting row label whose concise explanation opens on hover, focus, or tap without taking extra row height. */
export function SettingLabel({ label, hint, children }: { label: string; hint?: string; children?: ReactNode }) {
  return (
    <div className="setting-label">
      <span>{label}</span>
      {hint && <InfoTip text={hint} />}
      {children}
    </div>
  );
}

export function List({ items, empty = "—" }: { items: string[]; empty?: string }) {
  if (!items.length) return <span className="muted">{empty}</span>;
  return (
    <ul className={rw.plain}>
      {items.map((item, i) => (
        <li key={i}>
          <code>{item}</code>
        </li>
      ))}
    </ul>
  );
}

/**
 * Long text kept to one line until asked for: a refused call's reason with a whole check log in
 * it, a run's summary, a failed step. The line reads as status icon · what it was · a one-line
 * gist; the icon — or the line — opens the whole thing below, in a bounded box that scrolls
 * rather than pushing the conversation away.
 */
export type OneLineTone = "ok" | "danger" | "warn" | "running";

export function OneLine({
  tone,
  icon,
  title,
  summary,
  className,
  children,
}: {
  tone: OneLineTone;
  icon?: ReactNode;
  title: string;
  summary?: string;
  className?: string;
  /** The full content. Without it the line cannot be opened and the icon is not a control. */
  children?: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  // Opened near the bottom of the conversation, the body would start off-screen: bring it in.
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (open) root.current?.scrollIntoView({ block: "nearest" });
  }, [open]);
  const more = children != null && children !== false;
  const toggle = () => more && setOpen(!open);
  const label = open ? "收起详情" : "展开详情";
  const words = (
    <>
      <span className={rw.onelineTitle} title={title}>
        {title}
      </span>
      {summary && <span className={rw.onelineSummary}>{summary}</span>}
    </>
  );
  return (
    <div ref={root} className={`${rw.oneline} ${rw[tone]} ${open ? rw.open : ""} ${className ?? ""}`}>
      <div className={rw.onelineHead}>
        {more ? (
          <button className={rw.onelineIcon} onClick={toggle} aria-expanded={open} aria-label={label} title={label}>
            {icon}
          </button>
        ) : (
          <span className={rw.onelineIcon} aria-hidden="true">
            {icon}
          </span>
        )}
        {more ? (
          <button className={rw.onelineMain} onClick={toggle} aria-expanded={open} title={summary}>
            {words}
          </button>
        ) : (
          <span className={rw.onelineMain} title={summary}>
            {words}
          </span>
        )}
      </div>
      {open && <div className={rw.onelineBody}>{children}</div>}
    </div>
  );
}
