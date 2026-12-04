import { useState } from "react";
import { Icon } from "../../ui";
import { IconButton } from "../../ui/IconButton";
import { dismissInstallJob, type InstallJobProgress } from "./useVendorActions";
import { vendorLabel } from "../../lib/models";
import { AdaptiveSheet } from "../../ui/AdaptiveSheet";
import styles from "./Services.module.css";

export type Job = { plugin: string; action: "install" | "upgrade"; argv: string[]; described_by?: string };

/** What a description says it came from, in words for the confirmation box. */
function describedBy(source?: string): string {
  if (!source || source === "built-in") return "内置描述";
  if (source === "config.toml") return "config.toml 里的覆盖";
  return source;
}

/** The confirmation: the exact command, where its description came from, and a reminder. */
export function InstallConfirm({ job, onCancel, onRun }: { job: Job; onCancel: () => void; onRun: () => void }) {
  const label = vendorLabel(job.plugin);
  return (
    <AdaptiveSheet open title={job.action === "install" ? `安装 ${label}` : `升级 ${label}`} onClose={onCancel} padded>
      <p className="setting-hint">将执行以下来自描述文件的命令：</p>
      <pre className="cli-out">{job.argv.join(" ")}</pre>
      <p className="setting-hint">描述来自：{describedBy(job.described_by)}</p>
      <div className={`row ${styles.confirmActions}`}>
        <button className="ghost" onClick={onCancel}>
          取消
        </button>
        <button className="primary" onClick={onRun}>
          执行
        </button>
      </div>
    </AdaptiveSheet>
  );
}

/** What the running install printed, last lines first thing shown; the rest folds away. */
export function InstallProgress({ job }: { job: InstallJobProgress }) {
  const [expanded, setExpanded] = useState(false);
  const shown = expanded ? job.lines : job.lines.slice(-6);
  const running = !job.done;
  return (
    <div className="cli-job">
      <div className="cli-job-head">
        <span className="chip small">
          {running ? (job.action === "install" ? "安装中" : "升级中") : job.done?.ok ? "完成" : "失败"}
        </span>
        {job.dropped > 0 && <span className="muted small">{job.dropped} 行未显示</span>}
        {job.lines.length > 6 && (
          <button type="button" className="ghost small" onClick={() => setExpanded((x) => !x)}>
            {expanded ? "收起" : "展开全部"}
          </button>
        )}
        {job.done && (
          <>
            <span className="spacer" />
            <IconButton label="关闭安装通知" onClick={() => dismissInstallJob(job.plugin)}>
              <Icon name="close" size={14} />
            </IconButton>
          </>
        )}
      </div>
      <pre className="cli-out">{shown.join("\n") || "…"}</pre>
      {job.done && !job.done.ok && <div className="cli-done bad">{job.done.reason ?? "失败"}</div>}
    </div>
  );
}
