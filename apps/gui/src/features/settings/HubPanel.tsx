// 设置 → Hub: what the local hub is doing and the buttons to start, stop and restart it. Props only.
import { useState } from "react";
import { ChevronRight, RefreshCw } from "lucide-react";
import { Banner } from "../../ui/Banner";
import { Button } from "../../ui/Button";
import { Tooltip } from "../../ui/Tooltip";
import type { HubView } from "./hubModel";
import styles from "./HubPanel.module.css";

export type HubPanelProps = {
  view: HubView;
  /** The action under way, if any: its buttons wait. */
  busy?: "start" | "stop" | "restart";
  error?: string;
  onStart: () => void;
  /** `agents`: stop the agents' processes too. */
  onStop: (agents: boolean) => void;
  onRestart: () => void;
  logs: { open: boolean; lines?: string[]; error?: string; loading?: boolean };
  onToggleLogs: () => void;
  onRefreshLogs: () => void;
};

const DOT = { running: styles.ok, stopped: styles.off, down: styles.bad } as const;

export function HubPanel({ view, busy, error, onStart, onStop, onRestart, logs, onToggleLogs, onRefreshLogs }: HubPanelProps) {
  const [asking, setAsking] = useState(false);
  const wait = busy !== undefined;
  const stop = (agents: boolean) => {
    setAsking(false);
    onStop(agents);
  };
  return (
    <div className={styles.page}>
      {error && <Banner tone="error">{error}</Banner>}
      <dl className={styles.card}>
        <div className={styles.row}>
          <dt>状态</dt>
          <dd>
            <span className={`${styles.dot} ${DOT[view.state]}`} aria-hidden="true" />
            {busy === "start" ? "启动中…" : busy === "stop" ? "停止中…" : busy === "restart" ? "重启中…" : view.stateWord}
          </dd>
        </div>
        <div className={styles.row}>
          <dt>
            <Tooltip text="正在运行的后台 Hub 的版本">
              <span>版本</span>
            </Tooltip>
          </dt>
          <dd className={styles.mono}>{view.version}</dd>
        </div>
        <div className={styles.row}>
          <dt>运行时长</dt>
          <dd>{view.uptime}</dd>
        </div>
        <div className={styles.row}>
          <dt>
            <Tooltip text="状态是「进行中」或「启动中」的 agent">
              <span>在干活</span>
            </Tooltip>
          </dt>
          <dd>{view.busy === null ? "—" : `${view.busy} 个`}</dd>
        </div>
      </dl>

      {view.update && (
        <Banner
          actions={
            <Button size="sm" variant="primary" disabled={wait} onClick={onRestart}>
              重启换新
            </Button>
          }
        >
          有新版本 {view.update}
        </Banner>
      )}

      {asking ? (
        <div className={styles.ask} role="group" aria-label="停止 Hub">
          <span>连 agent 一起停？</span>
          <Button variant="danger" disabled={wait} onClick={() => stop(true)}>一起停</Button>
          <Button disabled={wait} onClick={() => stop(false)}>只停 Hub</Button>
          <Button variant="ghost" onClick={() => setAsking(false)}>取消</Button>
        </div>
      ) : (
        <div className={styles.actions}>
          {view.canStart && <Button variant="primary" disabled={wait} onClick={onStart}>启动</Button>}
          {view.canRestart && (
            <Tooltip text="停掉后台 Hub，用安装包里的版本重新启动">
              <span>
                <Button disabled={wait} onClick={onRestart}>重启</Button>
              </span>
            </Tooltip>
          )}
          {view.canStop && <Button disabled={wait} onClick={() => setAsking(true)}>停止</Button>}
        </div>
      )}

      <section className={styles.logs}>
        <div className={styles.logHead}>
          <button type="button" className={styles.toggle} aria-expanded={logs.open} onClick={onToggleLogs}>
            <ChevronRight size={16} strokeWidth={1.75} className={logs.open ? `${styles.chev} ${styles.chevOpen}` : styles.chev} aria-hidden="true" />
            最近日志
          </button>
          {logs.open && (
            <Tooltip text="重新读取">
              <button type="button" className={styles.refresh} aria-label="刷新日志" disabled={logs.loading} onClick={onRefreshLogs}>
                <RefreshCw size={14} strokeWidth={1.75} />
              </button>
            </Tooltip>
          )}
        </div>
        {logs.open &&
          (logs.error ? (
            <p className={styles.empty}>{logs.error}</p>
          ) : logs.lines ? (
            <pre className={styles.log} tabIndex={0}>{logs.lines.join("\n") || "日志是空的"}</pre>
          ) : (
            <p className={styles.empty}>读取中…</p>
          ))}
      </section>
    </div>
  );
}
