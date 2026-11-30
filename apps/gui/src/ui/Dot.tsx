import { STATUS_WORD, type Status } from "./Status";
import styles from "./Dot.module.css";

export type DotProps = {
  status: Status;
  /** Spoken name of the dot; defaults to the status word. */
  label?: string;
};

export function Dot({ status, label }: DotProps) {
  return <span className={`${styles.dot} ${status === "idle" ? "" : styles[status]}`} role="img" aria-label={label ?? STATUS_WORD[status]} />;
}
