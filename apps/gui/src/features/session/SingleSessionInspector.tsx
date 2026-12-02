import type { Agent } from "@bindings/Agent";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { RunDetail } from "@bindings/RunDetail";
import type { Task } from "@bindings/Task";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { Avatar } from "../../components";
import { DEFAULT_EFFORT_LABEL, effortLabel, effortOf, speedLabel, speedOf, speedsOf } from "../../lib/models";
import { isChat, wsKey } from "../../lib/projectView";
import { runHash } from "../../lib/routes";
import { agentTone, statusLabel } from "../../lib/status";
import { taskState } from "../../lib/taskState";
import { displayName, sessionHref } from "../../lib/text";
import { openTool } from "../../panes";
import { StateWord } from "../../parts";
import { Dot, Icon, VendorMark } from "../../ui";
import { RailSection } from "./RailSection";
import { formatInspectorPath, summarizeSessionChanges } from "./model";
import styles from "./Session.module.css";

const MAX_CHANGED_FILES = 6;

export function SingleSessionInspector({
  agent,
  plugins,
  turns,
  tasks,
  led,
  everyone,
}: {
  agent: Agent;
  plugins?: PluginInfo[];
  turns: TranscriptTurn[];
  tasks: { run: RunDetail["run"]; task: Task }[];
  led: RunDetail[];
  everyone: Agent[];
}) {
  const effort = effortOf(agent.config);
  const effortName = effort ? effortLabel(effort) : undefined;
  const nonDefaultEffort = effortName && effortName !== DEFAULT_EFFORT_LABEL ? effortName : undefined;
  const speed = speedOf(agent.config);
  const speedName = speed ? speedLabel(speedsOf(plugins?.find((p) => p.name === agent.plugin), agent.model), speed) : undefined;
  const modeMeta = [nonDefaultEffort, speedName].filter(Boolean).join(" · ");
  const account = (agent.config as Record<string, unknown> | null)?.account;

  const chatOnly = isChat(agent);
  const loc = formatInspectorPath(agent.cwd);
  const changes = summarizeSessionChanges(turns);
  const visibleFiles = changes.files.slice(0, MAX_CHANGED_FILES);

  const team = led.flatMap((d) =>
    d.tasks.flatMap((task) => {
      const a = everyone.find((x) => x.id === task.assignee);
      return a && a.id !== agent.id ? [{ agent: a, task, run: d.run }] : [];
    }),
  );

  const checkout = led
    .map((d) => d.run)
    .find((r) => !r.in_place && r.branch && wsKey(agent.cwd).includes(`/${r.branch.split("/").pop()}/integration`));

  return (
    <div className={styles.inspectorRail}>
      <RailSection
        id="inspector-changes"
        title="改动与文件"
        aside={changes.files.length > 0 ? `${changes.files.length} 个` : undefined}
        defaultOpen
      >
        {changes.files.length > 0 ? (
          <>
            <button
              type="button"
              className={`${styles.inspectorRow} ${styles.inspectorRowBtn}`}
              onClick={() => openTool("changes", { agent: agent.name })}
              title="在工具列里看每一轮的改动"
            >
              <Icon name="diff" size={14} />
              <span className={styles.inspectorMain}>{changes.files.length} 个改动文件</span>
              <span className={styles.inspectorStat}>
                <span className={styles.inspectorAdd}>+{changes.totalAdded}</span>
                <span className={styles.inspectorDel}>−{changes.totalRemoved}</span>
              </span>
            </button>
            {visibleFiles.map((f) => (
              <button
                key={f.path}
                type="button"
                className={`${styles.inspectorRow} ${styles.inspectorRowBtn}`}
                onClick={() => openTool("changes", { agent: agent.name, turn: f.turnId, file: f.path })}
                title={f.path}
              >
                <span className={styles.inspectorMain}>{f.name}</span>
                <span className={styles.inspectorStat}>
                  {f.added > 0 && <span className={styles.inspectorAdd}>+{f.added}</span>}
                  {f.removed > 0 && <span className={styles.inspectorDel}>−{f.removed}</span>}
                </span>
              </button>
            ))}
            {changes.files.length > visibleFiles.length && (
              <button
                type="button"
                className={`${styles.inspectorRow} ${styles.inspectorRowBtn}`}
                onClick={() => openTool("changes", { agent: agent.name })}
              >
                <span className={styles.inspectorSub}>查看全部 {changes.files.length} 个改动</span>
              </button>
            )}
          </>
        ) : (
          <p className={styles.inspectorMuted}>暂无代码改动</p>
        )}
        {!chatOnly && (
          <button
            type="button"
            className={`${styles.inspectorRow} ${styles.inspectorRowBtn}`}
            onClick={() => openTool("files", { agent: agent.name })}
            title="在工具列里浏览工作区文件"
          >
            <Icon name="folder" size={14} />
            <span className={styles.inspectorMain}>浏览文件</span>
          </button>
        )}
      </RailSection>

      <RailSection
        id="inspector-env"
        title="环境与参数"
        aside={agent.model ?? undefined}
        defaultOpen
      >
        {chatOnly ? (
          <div className={styles.inspectorRow}>
            <Icon name="chat" size={14} />
            <span className={styles.inspectorMain}>纯对话</span>
          </div>
        ) : (
          <div className={styles.inspectorRow} title={loc.full}>
            <Icon name="folder" size={14} />
            <span className={styles.inspectorMain}>{loc.name}</span>
            {loc.parent && <span className={styles.inspectorSub}>{loc.parent}</span>}
          </div>
        )}
        {checkout && (
          <div className={styles.inspectorRow} title={checkout.branch ?? undefined}>
            <Icon name="branch" size={14} />
            <span className={styles.inspectorMain}>
              <code>{checkout.branch}</code>
            </span>
          </div>
        )}
        <div className={styles.inspectorRow}>
          <VendorMark plugin={agent.plugin} size={14} />
          <span className={styles.inspectorMain}>{agent.model ?? "插件默认模型"}</span>
        </div>
        {modeMeta && (
          <div className={styles.inspectorRow}>
            <Icon name="brain" size={14} />
            <span className={styles.inspectorMain}>{modeMeta}</span>
          </div>
        )}
        {typeof account === "string" && account && (
          <div className={styles.inspectorRow}>
            <Icon name="account" size={14} />
            <span className={styles.inspectorMain}>{account}</span>
          </div>
        )}
      </RailSection>

      {tasks.length > 0 && (
        <RailSection id="inspector-tasks" title="任务" aside={`${tasks.length} 个`} defaultOpen>
          {tasks.map(({ run, task }) => (
            <a key={task.id} className={`${styles.inspectorRow} ${styles.inspectorRowBtn}`} href={runHash(run, task.id)} title={`${task.title} · ${run.title}`}>
              <code className="bare">#{task.key}</code>
              <span className={styles.inspectorMain}>{task.title}</span>
              <StateWord state={taskState(task)} />
            </a>
          ))}
        </RailSection>
      )}

      {team.length > 0 && (
        <RailSection id="inspector-team" title="团队成员" aside={`${team.length} 人`} defaultOpen>
          {team.map(({ agent: a, task, run }) => (
            <a key={task.id} className={`${styles.inspectorRow} ${styles.inspectorRowBtn}`} href={sessionHref(a)} title={`${task.title} · ${run.title}`}>
              <Avatar agent={a} size={16} />
              <span className={styles.inspectorMain}>
                {displayName(a)} <span className={styles.inspectorSub}>#{task.key} {task.title}</span>
              </span>
              <Dot tone={agentTone(a.status)} title={statusLabel(a.status)} />
            </a>
          ))}
        </RailSection>
      )}
    </div>
  );
}
