import { useState, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import styles from "./Session.module.css";

const SECTION_STORAGE_PREFIX = "ca.railSection.";

function readOpen(id: string, defaultOpen: boolean): boolean {
  try {
    const raw = localStorage.getItem(`${SECTION_STORAGE_PREFIX}${id}`);
    if (raw === "1") return true;
    if (raw === "0") return false;
  } catch {
    // Ignore storage errors and fall back to default.
  }
  return defaultOpen;
}

function writeOpen(id: string, open: boolean) {
  try {
    localStorage.setItem(`${SECTION_STORAGE_PREFIX}${id}`, open ? "1" : "0");
  } catch {
    // Ignore storage errors.
  }
}

/** Independently collapsible disclosure section shared across Team and Single-Session right rails. */
export function RailSection({
  id,
  title,
  aside,
  defaultOpen = true,
  action,
  compact = false,
  className,
  children,
}: {
  id: string;
  title: ReactNode;
  aside?: ReactNode;
  defaultOpen?: boolean;
  action?: ReactNode;
  compact?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(() => readOpen(id, defaultOpen));

  const toggle = () => {
    setOpen((prev) => {
      const next = !prev;
      writeOpen(id, next);
      return next;
    });
  };

  return (
    <section className={`${compact ? styles.railSubSection : styles.railSection} ${className ?? ""}`.trim()}>
      <div className={styles.railSectionHead}>
        <button
          type="button"
          className={styles.railSectionToggle}
          onClick={toggle}
          aria-expanded={open}
        >
          <ChevronRight
            size={13}
            strokeWidth={1.75}
            absoluteStrokeWidth
            aria-hidden="true"
            className={styles.railSectionChev}
          />
          <span className={styles.railSectionTitle}>{title}</span>
          {aside != null && <span className={styles.railSectionAside}>{aside}</span>}
        </button>
        {action}
      </div>
      {open && <div className={styles.railSectionBody}>{children}</div>}
    </section>
  );
}
