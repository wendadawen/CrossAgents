import type { Agent } from "@bindings/Agent";
import { ErrorBox } from "../../components";
import { conversationName } from "../../lib/workGroup";
import { navigate, replaceNavigate } from "../../router";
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
  const gone = !!error && /not found|not_found|不存在/i.test(error);
  const cachedAgent = agents?.find((a) => a.id === name || a.name.toLowerCase() === name.toLowerCase());
  const title = gone
    ? "对话不存在"
    : head?.loadingTitle ?? (cachedAgent ? conversationName(cachedAgent, members) : error ? "加载失败" : "加载中…");
  return (
    <section className="pane">
      <div className="topbar">
        <NarrowBackButton />
        <span className="title">{title}</span>
      </div>
      <div className="page-inner">
        {gone ? (
          <div className={`empty ${styles.missingEmpty}`}>
            <h1>这个对话已经不在了</h1>
            <p className="muted small">它可能已被删除、归档清理，或不再存在于当前工作区。</p>
            <div className={styles.missingActions}>
              <button type="button" className={`primary ${styles.missingBtn}`} onClick={() => navigate("new")}>
                新建对话
              </button>
              <button type="button" className={`ghost ${styles.missingBtn}`} onClick={() => replaceNavigate()}>
                返回列表
              </button>
              {onClose && (
                <button type="button" className={`ghost ${styles.missingBtn}`} onClick={onClose}>
                  关闭这一栏
                </button>
              )}
            </div>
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
