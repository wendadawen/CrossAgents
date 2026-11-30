import type { ReactNode } from "react";
import styles from "./IconButton.module.css";

export type IconButtonProps = {
  /** The icon. */
  children: ReactNode;
  /** What the button does; read by screen readers and shown as the native hint. */
  label: string;
  /** For a toggle (a panel that is open): sets aria-pressed. Leave out for a plain button. */
  pressed?: boolean;
  disabled?: boolean;
  onClick?: () => void;
};

export function IconButton({ children, label, pressed, disabled, onClick }: IconButtonProps) {
  return (
    <button type="button" className={styles.ib} aria-label={label} aria-pressed={pressed} disabled={disabled} onClick={onClick}>
      {children}
    </button>
  );
}
