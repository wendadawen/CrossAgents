import { STATUS_WORD, type Status } from "./Status";
import styles from "./StatusWord.module.css";

export type StatusWordProps = {
  status: Status;
  /** Replaces the standard word (e.g. 排队, 退回 on a task row). */
  children?: string;
};

export function StatusWord({ status, children }: StatusWordProps) {
  return <span className={`${styles.word} ${status === "idle" ? "" : styles[status]}`}>{children ?? STATUS_WORD[status]}</span>;
}
