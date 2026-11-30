import type { ReactNode } from "react";
import { AlertTriangle, Info, X } from "lucide-react";
import styles from "./Banner.module.css";

export type BannerProps = {
  /** 提示 / 错误。 */
  tone?: "info" | "error";
  /** 一句话；放不下时截断。 */
  children: ReactNode;
  /** 右边的动作（Button），最多两个。 */
  actions?: ReactNode;
  /** 0–100：下载之类有进度的提示，在文字下面画一条细线。 */
  progress?: number;
  /** 给了就显示关闭按钮。 */
  onClose?: () => void;
};

export function Banner({ tone = "info", children, actions, progress, onClose }: BannerProps) {
  return (
    <div className={`${styles.banner} ${tone === "error" ? styles.error : ""}`} role={tone === "error" ? "alert" : "status"}>
      <div className={styles.row}>
        <span className={styles.icon} aria-hidden="true">
          {tone === "error" ? <AlertTriangle size={14} /> : <Info size={14} />}
        </span>
        <span className={styles.text}>{children}</span>
        {actions ? <span className={styles.actions}>{actions}</span> : null}
        {onClose ? (
          <button type="button" className={styles.close} aria-label="关闭提示" onClick={onClose}>
            <X size={14} />
          </button>
        ) : null}
      </div>
      {progress !== undefined ? (
        <progress className={styles.track} value={Math.max(0, Math.min(100, progress))} max={100} aria-hidden="true" />
      ) : null}
    </div>
  );
}
