import type { ReactNode } from "react";
import styles from "./Button.module.css";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "wait";

export type ButtonProps = {
  children: ReactNode;
  /** 主 / 次 / 轻 / 危险 / 等你。 */
  variant?: ButtonVariant;
  size?: "default" | "sm";
  disabled?: boolean;
  type?: "button" | "submit";
  onClick?: () => void;
};

export function Button({ children, variant = "secondary", size = "default", disabled, type = "button", onClick }: ButtonProps) {
  const cls = [styles.btn, styles[variant], size === "sm" ? styles.sm : ""].filter(Boolean).join(" ");
  return (
    <button type={type} className={cls} disabled={disabled} onClick={onClick}>
      {children}
    </button>
  );
}
