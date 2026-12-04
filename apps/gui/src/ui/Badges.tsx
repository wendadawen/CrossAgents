import type { ReactNode } from "react";
import { DetailDisclosure } from "./DetailDisclosure";
import { errorPresentation } from "../lib/errors";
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
  if (!error) return null;
  const { summary, detail } = errorPresentation(error);
  return (
    <div className="error" role="alert">
      {detail ? <DetailDisclosure summary={summary} detail={detail} /> : summary}
    </div>
  );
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
 * gist; the line opens the whole thing below, in a bounded box that scrolls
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
  const more = children != null && children !== false;
  const words = (
    <>
      <span className={rw.onelineIcon} aria-hidden="true">{icon}</span>
      <span className={rw.onelineTitle}>{title}</span>
      {summary && <span className={rw.onelineSummary}>{summary}</span>}
    </>
  );
  const rootClass = `${rw.oneline} ${rw[tone]} ${className ?? ""}`;
  if (!more) return <div className={rootClass}><div className={rw.onelineMain}>{words}</div></div>;
  const content = typeof children === "string"
    ? { detail: children }
    : { children };
  return (
    <DetailDisclosure
      mode="row"
      className={rootClass}
      triggerClassName={rw.onelineMain}
      bodyClassName={rw.onelineBody}
      summary={words}
      {...content}
    />
  );
}
