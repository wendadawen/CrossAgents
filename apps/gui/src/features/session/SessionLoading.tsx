import type { Agent } from "@bindings/Agent";
import { ErrorBox } from "../../components";
import { conversationName } from "../../lib/workGroup";
import { NarrowBackButton } from "../../shell/BackButton";
import type { HeaderExtras } from "./types";
import styles from "./Session.module.css";

/** Loading / missing / error state rendered before a session transcript is ready. */
export function SessionLoading({
  name,
  error,
  agents,
  members,
  head,
  onReload,
  onClose,
}: {
  name: string;
  error?: string;
  agents?: Agent[];
  members: ReadonlySet<string>;
  head?: HeaderExtras;
  onReload: () => void;
  onClose?: () => void;
}) {
  const gone = !!error && /not found/i.test(error);
  const cachedAgent = agents?.find((a) => a.id === name || a.name.toLowerCase() === name.toLowerCase());
  return (
    <section className="pane">
      <div className="topbar">
        <NarrowBackButton />
        <span className="title">
          {head?.loadingTitle ?? (cachedAgent ? conversationName(cachedAgent, members) : "加载中…")}
        </span>
      </div>
      <div className="page-inner">
        {gone ? (
          <div className="empty">
            <h1>这个对话已经不在了</h1>
            {onClose && <button onClick={onClose}>关闭这一栏</button>}
          </div>
        ) : error ? (
          <>
            <ErrorBox error={error} />
            <button type="button" className={`ghost small ${styles.retryBtn}`} onClick={onReload}>
              重试
            </button>
          </>
        ) : (
          <p className="muted">加载中…</p>
        )}
      </div>
    </section>
  );
}
