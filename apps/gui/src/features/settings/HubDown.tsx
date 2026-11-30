// The main area while the local hub is not running: one sentence and the way back. Props only.
import { Button } from "../../ui/Button";
import styles from "./HubDown.module.css";

export type HubDownProps = {
  /** True after the person stopped it: the desktop does not start it again by itself. */
  stopped: boolean;
  busy?: boolean;
  error?: string;
  onStart: () => void;
};

export function HubDown({ stopped, busy, error, onStart }: HubDownProps) {
  return (
    <div className={styles.box} role="status" title={stopped ? "你停止了它，不会自动启动" : "后台 Hub 没有响应"}>
      <h2 className={styles.title}>Hub 没在运行</h2>
      {error && <p className={styles.error}>{error}</p>}
      <Button variant="primary" disabled={busy} onClick={onStart}>
        {busy ? "启动中…" : "启动"}
      </Button>
    </div>
  );
}
