import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import type { Agent } from "@bindings/Agent";
import type { AgentProfile } from "@bindings/AgentProfile";
import { ArrowUpRight, RefreshCw } from "lucide-react";
import { api, errorText } from "../api";
import {
  AVATAR_COLORS,
  Avatar,
  CopyCommand,
  ErrorBox,
  Field,
  InfoTip,
  StatusChip,
  Vendor,
  VendorMark,
  agentTone,
  sessionLabel,
  sessionHref,
  useAgents,
} from "../components";
import { onHubEvent, usePlugins, useSharedHubResource } from "../hub";
import { useArmed } from "../parts";
import { AvatarChoice } from "./AvatarGallery";
import { ConnectExternal, ConnectInstructions } from "./External";
import { prettyModel, vendorLabel } from "../lib/models";
import { cursorMode, reasoningModels, usesVariantReasoning } from "../lib/reasoning";
import { installBusy, installingLabel, installingOf, installRefusedText } from "../lib/installState";
import { permissionOf, type PermissionChoice } from "../lib/permission";
import { useOperation } from "../lib/features";
import { hubSubject } from "../lib/perspective";
import { useHubPerspective } from "../lib/usePerspective";
import { PermissionPicks } from "../permissionPicks";
import { unusableOf } from "../lib/unusable";
import type { ConnectInfo } from "@bindings/ConnectInfo";
import type { CliInfo } from "@bindings/CliInfo";

/**
 * Default-collapsed external MCP client registration panel, hosted inside 设置 → 连接.
 */
export function ExternalMcpSection() {
  const agents = useAgents();
  const runs = useSharedHubResource(
    "runIds",
    () => api.listRuns().then((r) => new Set(r.runs.map((x) => x.id))),
    (e) => e.type.startsWith("run."),
  );
  const [editing, setEditing] = useState<"external" | Agent>();
  // Opened from a card's 「去设置权限」: the editor scrolls to the permission choice and focuses it.
  const [focusPermission, setFocusPermission] = useState(false);
  const [connect, setConnect] = useState<ConnectInfo>();
  const external = (agents.data ?? [])
    .filter((a) => !a.archived_at && a.plugin === "external")
    .sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
  // A run that was deleted no longer exists to link to (docs/tasks/R1.md §3.2).
  const runIds = runs.data ?? new Set<string>();
  const edit = (agent: Agent, atPermission = false) => {
    setFocusPermission(atPermission);
    setEditing(agent);
  };
  const done = () => {
    setFocusPermission(false);
    setEditing(undefined);
  };
  const renderAgent = (agent: Agent) =>
    typeof editing === "object" && editing.id === agent.id ? (
      <ProfileEditor key={agent.id} agent={agent} focusPermission={focusPermission} onDone={done} />
    ) : (
      <SessionRow
        key={agent.id}
        agent={agent}
        runIds={runIds}
        onEdit={() => edit(agent)}
        onPermission={() => edit(agent, true)}
        onConnect={() => api.connectAgent(agent.id).then(setConnect)}
      />
    );

  return (
    <section className="settings-section" data-section="external-mcp">
      <details className="settings-sessions external-mcp-fold">
        <summary>
          <span className="title-with-tip">
            外部接入（MCP）
            {external.length > 0 && <span className="chip">{external.length}</span>}
          </span>
        </summary>
        <div className="settings-session-content">
          <div className="row" style={{ alignItems: "center", flexWrap: "wrap", gap: 8 }}>
            <span className="setting-hint" style={{ flex: "1 1 200px" }}>
              让别处运行的 Claude Code、Codex、Cursor 等通过 MCP 接入协同。
            </span>
            {editing !== "external" && (
              <button
                type="button"
                className="ghost small"
                onClick={() => setEditing("external")}
                title="让别处运行的客户端通过 MCP 接入"
              >
                接入外部客户端
              </button>
            )}
          </div>
          <ErrorBox error={agents.error} />
          {editing === "external" && <ConnectExternal onDone={done} />}
          {connect && <ConnectInstructions info={connect} onDone={() => setConnect(undefined)} />}
          {external.length > 0 ? (
            <div className="settings-session-list">{external.map(renderAgent)}</div>
          ) : (
            agents.data && editing !== "external" && <p className="setting-hint">还没有接入外部客户端。</p>
          )}
        </div>
      </details>
    </section>
  );
}

/** Where a CLI came from, as `PluginInfo.cli.source` names it. */
const CLI_SOURCE: Record<string, string> = {
  config: "配置指定",
  env: "环境变量",
  path: "PATH",
  native: "原生安装",
  bundled: "桌面版自带",
};

/** How many times a row that says it is asking is read again before the poll gives up. */
const PROBE_POLLS = 40;

/**
 * CLI engine card for a single vendor (`pluginName`), hosted inside 设置 → AI 服务.
 */
export function VendorCliSection({
  pluginName,
  hasAccounts = false,
}: {
  pluginName: string;
  hasAccounts?: boolean;
}) {
  const plugins = usePlugins();
  const [confirm, setConfirm] = useState<Job>();
  const [jobs, setJobs] = useState<Record<string, Progress>>({});
  // A click the hub refused because that plugin already has a job: said in words, per row.
  const [refused, setRefused] = useState<{ plugin: string; text: string }>();
  // The POST is out; the probes themselves show in each row's `probing`.
  const [asking, setAsking] = useState(false);
  const [askError, setAskError] = useState<string>();
  // The self-check POST is out for this plugin; afterwards the row's `self_checking` says it.
  const [checking, setChecking] = useState<string>();
  const [checkError, setCheckError] = useState<{ plugin: string; text: string }>();
  const reload = plugins.reload;

  const selfCheck = useCallback(
    (plugin: string) => {
      setChecking(plugin);
      setCheckError(undefined);
      api
        .selfCheckPlugin(plugin)
        .catch((err) => setCheckError({ plugin, text: errorText(err) }))
        .finally(() => {
          setChecking(undefined);
          reload();
        });
    },
    [reload],
  );

  const refresh = useCallback(() => {
    setAsking(true);
    api
      .refreshPlugins()
      .then(() => setAskError(undefined))
      .catch((err) => setAskError(errorText(err)))
      .finally(() => {
        setAsking(false);
        reload();
      });
  }, [reload]);

  useEffect(
    () =>
      onHubEvent((e) => {
        if (e.type === "cli.install.started") {
          const { plugin, action } = e.data;
          setJobs((all) => ({ ...all, [plugin]: { plugin, action, lines: [], dropped: 0 } }));
        } else if (e.type === "cli.install.output") {
          const { plugin, line, dropped } = e.data;
          setJobs((all) => {
            const job = all[plugin];
            if (!job) return all;
            // Only the tail is kept: an installer may print thousands of lines.
            return { ...all, [plugin]: { ...job, lines: [...job.lines, line].slice(-200), dropped } };
          });
        } else if (e.type === "cli.install.finished") {
          const { plugin, ok, reason, code } = e.data;
          setRefused((said) => (said?.plugin === plugin ? undefined : said));
          setJobs((all) => {
            const job = all[plugin];
            if (!job) return all;
            return { ...all, [plugin]: { ...job, done: { ok, reason: reason ?? undefined, code: code ?? undefined } } };
          });
        }
      }),
    [],
  );

  const plugin = (plugins.data ?? []).find((p) => p.name === pluginName);
  const cli = plugin?.cli;
  const probing = !!cli?.probing;
  const selfChecking = !!cli?.self_checking;
  const detecting = asking || probing;

  useEffect(() => {
    if (!probing) return;
    let left = PROBE_POLLS;
    const timer = setInterval(() => {
      reload();
      if (--left <= 0) clearInterval(timer);
    }, 1500);
    return () => clearInterval(timer);
  }, [probing, reload]);

  useEffect(() => {
    if (!selfChecking) return;
    let left = 45;
    const timer = setInterval(() => {
      reload();
      if (--left <= 0) clearInterval(timer);
    }, 2000);
    return () => clearInterval(timer);
  }, [selfChecking, reload]);

  async function start(job: Job) {
    setConfirm(undefined);
    setRefused(undefined);
    try {
      if (job.action === "install") await api.installPlugin(job.plugin);
      else await api.upgradePlugin(job.plugin);
    } catch (err) {
      if (installBusy(err)) {
        setRefused({ plugin: job.plugin, text: installRefusedText(err, job.action) });
        reload();
        return;
      }
      setJobs((all) => ({
        ...all,
        [job.plugin]: { plugin: job.plugin, action: job.action, lines: [], dropped: 0, done: { ok: false, reason: errorText(err) } },
      }));
    }
  }

  return (
    <section className="settings-section">
      <div className="settings-head">
        <h2>CLI 引擎</h2>
        <span className="setting-hint">本机共用引擎 · 所有账号共用同一 CLI、升级与文档</span>
        <div className="spacer" />
        <button
          type="button"
          className="ghost small"
          onClick={() => refresh()}
          disabled={detecting}
          title="重新在 PATH 和安装目录里查找 CLI，并重新探测版本"
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <RefreshCw
              size={13}
              aria-hidden
              style={detecting ? { animation: "spin 1s linear infinite" } : undefined}
            />
            {detecting ? "检测中…" : "重新检测"}
          </span>
        </button>
      </div>
      <ErrorBox error={plugins.error ?? askError} />
      {!plugins.data && !plugins.error ? (
        <div className="setting-card">
          <div className="setting-line">
            <span className="setting-hint">正在检测 CLI 状态…</span>
          </div>
        </div>
      ) : !cli || !plugin ? (
        <div className="setting-card">
          <div className="setting-line">
            <span className="setting-hint">该服务无需单独安装本地 CLI。</span>
          </div>
        </div>
      ) : (
        <div className="setting-card">
          {(() => {
            const p = plugin;
            const job = jobs[p.name];
            const busy = installingOf(cli, job);
            return (
              <div className="setting-line cli-line" key={p.name}>
                <div className="model-name">
                  <div className="setting-label">
                    <VendorMark plugin={p.name} size={16} />
                    {vendorLabel(p.name)}
                  </div>
                  <div className="setting-hint" title={cli.path ?? undefined}>
                    {cli.installed
                      ? `${cli.probing ? "检测版本中…" : (cli.version ?? "版本未知")} · ${CLI_SOURCE[cli.source ?? ""] ?? cli.source ?? "来源未知"}`
                      : "未安装"}
                  </div>
                  {cli.below_minimum && (
                    <div>
                      <span
                        className="chip small danger"
                        title={`低于描述文件的最低版本，这个服务不会被启用；升级到 ${cli.min_version} 或更新后才能用`}
                      >
                        版本过低（需 ≥ {cli.min_version}）
                      </span>
                    </div>
                  )}
                  {!cli.below_minimum && <VersionStanding cli={cli} />}
                </div>
                <div className="cli-actions">
                  {job ? (
                    <InstallProgress job={job} />
                  ) : (
                    <>
                      {busy && (
                        <span className="chip small" title="hub 正在执行它的安装命令，等它结束">
                          {installingLabel(busy)}…
                        </span>
                      )}
                      {cli.installed ? (
                        <>
                          {!hasAccounts && cli.version && !cli.below_minimum && (
                            <button
                              type="button"
                              className="ghost cli-check-btn"
                              disabled={!!busy || cli.self_checking || checking === p.name}
                              onClick={() => selfCheck(p.name)}
                              title="用这个 CLI 发一条真实的短对话，验证登录、网络与接口兼容"
                            >
                              {cli.self_checking || checking === p.name ? "自检中…" : "立即自检"}
                            </button>
                          )}
                          {cli.can_upgrade ? (
                            <button
                              type="button"
                              className="ghost"
                              disabled={!!busy}
                              onClick={() =>
                                setConfirm({
                                  plugin: p.name,
                                  action: "upgrade",
                                  argv: cli.upgrade_command ?? [],
                                  described_by: cli.described_by,
                                })
                              }
                            >
                              升级
                            </button>
                          ) : (
                            upgradeNote(cli) && <span className="setting-hint">{upgradeNote(cli)}</span>
                          )}
                          {p.name === "claude" && cli.installed_via === "npm" && (
                            <span className="setting-hint">
                              npm 版已弃用，可以运行 <code>claude install</code> 迁到原生安装
                            </span>
                          )}
                          {cli.docs && (
                            <a href={cli.docs} target="_blank" rel="noreferrer" className="small">
                              文档
                            </a>
                          )}
                        </>
                      ) : cli.install_command ? (
                        <>
                          <button
                            type="button"
                            className="primary"
                            disabled={!!busy}
                            onClick={() =>
                              setConfirm({
                                plugin: p.name,
                                action: "install",
                                argv: cli.install_command ?? [],
                                described_by: cli.described_by,
                              })
                            }
                          >
                            安装
                          </button>
                          {cli.docs && (
                            <a href={cli.docs} target="_blank" rel="noreferrer" className="small">
                              文档
                            </a>
                          )}
                        </>
                      ) : (
                        cli.install_hint && <CopyCommand command={cli.install_hint} />
                      )}
                    </>
                  )}
                </div>
                <SelfCheckStatus cli={cli} />
                {refused?.plugin === p.name && <div className="cli-done">{refused.text}</div>}
                {checkError?.plugin === p.name && <div className="cli-done bad">{checkError.text}</div>}
                {job?.done?.ok && (
                  <div className="cli-done ok">
                    {job.action === "install"
                      ? "安装完成，现在可以在下方添加并登录账号。"
                      : "升级完成"}
                  </div>
                )}
              </div>
            );
          })()}
        </div>
      )}
      {confirm && <InstallConfirm job={confirm} onCancel={() => setConfirm(undefined)} onRun={() => void start(confirm)} />}
    </section>
  );
}

type Job = { plugin: string; action: "install" | "upgrade"; argv: string[]; described_by?: string };
type Progress = {
  plugin: string;
  action: string;
  lines: string[];
  dropped: number;
  done?: { ok: boolean; reason?: string; code?: number };
};

/** What a description says it came from, in words for the confirmation box. */
function describedBy(source?: string): string {
  if (!source || source === "built-in") return "内置描述";
  if (source === "config.toml") return "config.toml 里的覆盖";
  return source;
}

/**
 * How this version has done here (docs/DESIGN.md §9.4): runs on this machine say more than the
 * series the driver was verified on. A version that failed on the protocol says so and names
 * the last one that worked; one that ran says so; one nobody ran yet says that.
 */
function VersionStanding({ cli }: { cli: CliInfo }) {
  const series = (cli.verified ?? []).join("、");
  const when = (at?: string) => (at ? new Date(at).toLocaleString() : "");
  switch (cli.version_status) {
    case "protocol_failed": {
      const text = cli.last_ok_at
        ? `${cli.version} 最近一次运行在协议上失败了，可能与 CrossAgents 不兼容`
        : `CLI 升级到 ${cli.version} 后首次运行即失败，可能与 CrossAgents 不兼容`;
      return (
        <div className="setting-hint" title={cli.protocol_fail_message ?? undefined}>
          <span className="chip small danger">可能不兼容</span> {text}
          {cli.last_good_version ? `；上一个可用版本是 ${cli.last_good_version}` : ""}
          {cli.last_protocol_fail_at ? `（${when(cli.last_protocol_fail_at)}）` : ""}
        </div>
      );
    }
    case "known_good":
      return (
        <div>
          <span className="chip small ok" title={`在这台机器上跑通过：${when(cli.last_ok_at)}`}>
            已跑通
          </span>
        </div>
      );
    case "untried":
      return (
        <div>
          <span
            className="chip small warn"
            title={
              series
                ? `驱动只在 ${series} 上验证过；这个版本还没在这里跑过，第一次运行或「立即自检」后就知道了`
                : "这个版本还没在这里跑过，第一次运行或「立即自检」后就知道了"
            }
          >
            这个版本还没跑过
          </span>
        </div>
      );
    case "verified":
      return null;
    default:
      // A hub that does not report runs yet: only the series says anything.
      return cli.unverified ? (
        <div>
          <span className="chip small warn" title={`驱动只在 ${series} 上验证过，这个版本仍可运行，但可能对不上它的接口`}>
            未验证版本
          </span>
        </div>
      ) : null;
  }
}

function SelfCheckStatus({ cli }: { cli: CliInfo }) {
  if (cli.self_checking) {
    return <div className="cli-check-result setting-hint">正在自检（验证登录、网络与接口）…</div>;
  }
  const status = cli.self_check_status;
  if (!status) return null;
  const badge =
    status === "ok"
      ? { cls: "ok", label: "自检通过" }
      : status === "auth_required"
        ? { cls: "warn", label: "未登录" }
        : status === "quota_error"
          ? { cls: "warn", label: "额度不足" }
          : status === "network_error"
            ? { cls: "warn", label: "网络受阻" }
            : status === "protocol_failed"
              ? { cls: "danger", label: "协议异常" }
              : { cls: "danger", label: "自检失败" };
  const ms = cli.self_check_latency_ms != null ? `${(cli.self_check_latency_ms / 1000).toFixed(1)}s` : undefined;
  const detail = [cli.self_check_message, ms].filter(Boolean).join(" · ");
  return (
    <div
      className="cli-check-result setting-hint"
      title={cli.self_check_at ? `最近自检：${new Date(cli.self_check_at).toLocaleString()}` : undefined}
    >
      <span className={`chip small ${badge.cls}`}>{badge.label}</span>
      {detail && <span className="cli-check-text">{detail}</span>}
    </div>
  );
}

/** Why no upgrade button is offered for what was found. */
function upgradeNote(cli: CliInfo): string | undefined {
  if (cli.can_upgrade || !cli.installed) return undefined;
  if (cli.source === "bundled") return "随桌面版更新";
  if (cli.source === "config" || cli.source === "env") return "由你的配置指定";
  return "没有对应的升级命令";
}

/** The confirmation: the exact command, where its description came from, and a reminder. */
function InstallConfirm({ job, onCancel, onRun }: { job: Job; onCancel: () => void; onRun: () => void }) {
  const label = vendorLabel(job.plugin);
  return (
    <div className="dialog-backdrop" onMouseDown={onCancel}>
      <div className="dialog" role="dialog" aria-modal="true" onMouseDown={(e) => e.stopPropagation()}>
        <h2>{job.action === "install" ? `安装 ${label}` : `升级 ${label}`}</h2>
        <p className="setting-hint">将执行以下来自描述文件的命令：</p>
        <pre className="cli-out">{job.argv.join(" ")}</pre>
        <p className="setting-hint">描述来自：{describedBy(job.described_by)}</p>
        <div className="row" style={{ justifyContent: "flex-end" }}>
          <button className="ghost" onClick={onCancel}>
            取消
          </button>
          <button className="primary" onClick={onRun}>
            执行
          </button>
        </div>
      </div>
    </div>
  );
}

/** What the running install printed, last lines first thing shown; the rest folds away. */
function InstallProgress({ job }: { job: Progress }) {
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
          <button className="ghost small" onClick={() => setExpanded((x) => !x)}>
            {expanded ? "收起" : "展开全部"}
          </button>
        )}
      </div>
      <pre className="cli-out">{shown.join("\n") || "…"}</pre>
      {job.done && !job.done.ok && <div className="cli-done bad">{job.done.reason ?? "失败"}</div>}
    </div>
  );
}

function SessionRow({
  agent,
  runIds,
  onEdit,
  onPermission,
  onConnect,
}: {
  agent: Agent;
  /** The runs that still exist; a chip links to one of those only. */
  runIds: Set<string>;
  onEdit: () => void;
  /** Opens the editor at its 权限 choice: the fix for a Cursor agent that cannot guard here. */
  onPermission: () => void;
  onConnect: () => void;
}) {
  const spawnedBy = (agent.config as Record<string, unknown> | null)?.spawned_by_run;
  const runId = typeof spawnedBy === "string" ? spawnedBy : undefined;
  const label = agent.topic?.trim() || sessionLabel(agent);
  const workspace = agent.home || agent.cwd;
  const project = workspace.split(/[\\/]/).filter(Boolean).at(-1) ?? workspace;
  const unusable = unusableOf(agent);
  return (
    <article className="settings-session" data-unusable={unusable ? "" : undefined}>
      <div className="settings-session-row">
        <div className="settings-session-identity">
          <Avatar agent={agent} size={30} />
          <div className="settings-session-who">
            <a className="settings-session-link" href={sessionHref(agent)} title={`打开会话：${label}`}>
              <span>{label}</span>
              <ArrowUpRight size={14} aria-hidden />
            </a>
            <div className="settings-session-context">
              {project && <span className="muted" title={workspace}>{project}</span>}
              {runId && runIds.has(runId) && <a href={`#/runs/${runId}`}>所属工作</a>}
              <Vendor plugin={agent.plugin} model={agent.model} title={agent.driver ?? undefined} />
            </div>
          </div>
        </div>
        <div className="settings-session-actions">
          <StatusChip status={agent.status} tone={agentTone(agent.status)} />
          {agent.plugin === "external" && (
            <button className="ghost small" onClick={onConnect} title="重新生成令牌和 MCP 配置">
              连接配置
            </button>
          )}
          <button className="ghost small" onClick={onEdit} aria-label={`编辑 ${label} 的设置`}>设置</button>
        </div>
      </div>
      {unusable && (
        <p className="member-unusable" title={unusable}>
          <span className="chip small danger">不可用</span>
          <span className="member-unusable-text">{unusable}</span>
          {/* The Cursor-on-Windows reason names the fix: a link straight to this agent's 权限. */}
          {agent.plugin === "cursor" && unusable.includes("Cursor cannot use this permission on Windows") && (
            <button
              type="button"
              className="ghost small"
              style={{ flex: "none" }}
              onClick={onPermission}
              title="打开这个 agent 的权限设置：改成「自动执行」它就能在这台机器上用了"
            >
              去设置权限
            </button>
          )}
        </p>
      )}
    </article>
  );
}

/** Edits an agent's card: name, face, persona, model. Agents are made by the start page or by a lead. */
export function ProfileEditor({ agent, onDone, focusPermission }: { agent: Agent; onDone: () => void; focusPermission?: boolean }) {
  const perspective = useHubPerspective();
  const plugins = usePlugins();
  const [profile, setProfile] = useState<AgentProfile>(agent.profile);
  const [model, setModel] = useState<string>();
  const [name, setName] = useState(agent.name);
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const remove = useArmed();
  const models = plugins.data?.find((p) => p.name === agent.plugin)?.models ?? [];
  const modelValue = model ?? agent.model ?? "";
  const claudeLike = agent.plugin === "claude" || agent.plugin === "codebuddy";
  const savedSources = settingSourcesOf(agent);
  const [sources, setSources] = useState<string | null>(savedSources);
  const savedHooks = allowHooksOf(agent);
  const [hooks, setHooks] = useState(savedHooks);
  const savedPermission = permissionOf(agent);
  const [permission, setPermission] = useState<PermissionChoice>(savedPermission);
  // Settings (permission, hooks, setting sources) are admin since #retier; a write device's 403
  // greys these fields with the hub's reason instead of failing on save.
  const settings = useOperation("agent.settings");
  const settingsDenied = settings.refused ? `改 agent 的设置需要「管理」（admin）级别，这个凭据不够。hub 说：${settings.reason}` : undefined;
  const permissionRef = useRef<HTMLDivElement>(null);
  const set = (patch: Partial<AgentProfile>) => setProfile((p) => ({ ...p, ...patch }));
  const preview = { ...agent, name: name.trim() || agent.name, profile } as Agent;

  // Arriving from a card's 「去设置权限」: the choice is the point of opening this form.
  useEffect(() => {
    if (!focusPermission) return;
    const el = permissionRef.current;
    if (!el) return;
    el.scrollIntoView({ block: "center" });
    el.querySelector<HTMLInputElement>("input:checked:not(:disabled)")?.focus();
  }, [focusPermission]);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(undefined);
    try {
      // By id: a rename in the same save must not lose the agent.
      if (name.trim() && name.trim() !== agent.name) await api.renameAgent(agent.id, name.trim());
      await api.updateProfile(agent.id, { ...profile, display_name: null });
      if ((modelValue.trim() || null) !== agent.model) await api.setModel(agent.id, modelValue.trim() || null);
      const settingsChanged =
        !settingsDenied &&
        ((claudeLike && (sources !== savedSources || hooks !== savedHooks)) ||
          permission !== savedPermission);
      if (settingsChanged) {
        await api.agentSettings(agent.id, {
          // A plugin that reads no settings files keeps whatever it had; the field is required.
          setting_sources: claudeLike ? sources : savedSources,
          ...(claudeLike ? { allow_hooks: hooks } : {}),
          permission,
        });
      }
      onDone();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="card form editor" onSubmit={submit}>
      <div className="editor-who">
        <Avatar agent={preview} size={56} />
        <div className="editor-face">
          <div className="row" style={{ gap: 8, alignItems: "flex-start" }}>
            <Field label={agent.name_source === "generated" ? "名字（自动起的，可以改）" : "名字"}>
              <input value={name} onChange={(e) => setName(e.target.value)} maxLength={32} placeholder="Luna" />
            </Field>
            <Field label="备注（可选）">
              <input value={profile.title ?? ""} onChange={(e) => set({ title: e.target.value })} placeholder="比如：管前端" />
            </Field>
            <Field label="头像（emoji 或两个字母）">
              <input value={profile.avatar ?? ""} onChange={(e) => set(e.target.value.trim() ? { avatar: e.target.value, avatar_image: null } : { avatar: e.target.value })} placeholder="🎨" maxLength={8} />
            </Field>
          </div>
          {/* Text with no picture also keeps the next upload from handing this session one. */}
          <AvatarChoice
            current={profile.avatar_image}
            onChoose={(id) => set({ avatar_image: id })}
            onText={() => set({ avatar_image: null, avatar: profile.avatar || Array.from(name.trim() || agent.name)[0]?.toUpperCase() || null })}
          />
          <div className="swatches" role="radiogroup" aria-label="头像颜色">
            {AVATAR_COLORS.map((c) => (
              <button
                type="button"
                key={c}
                className={`swatch av-${c} ${profile.color === c ? "on" : ""}`}
                onClick={() => set({ color: profile.color === c ? null : c })}
                aria-label={c}
                aria-checked={profile.color === c}
                role="radio"
              />
            ))}
          </div>
        </div>
      </div>

      <Field label="角色设定" hint="专长、语气或长期规则，不填也可。">
        <textarea rows={4} value={profile.persona ?? ""} onChange={(e) => set({ persona: e.target.value })} placeholder="可选" />
      </Field>

      <ModelField value={modelValue} models={reasoningModels(agent.plugin, models, modelValue)} plugin={agent.plugin} onChange={setModel} />
      {claudeLike && (
        <Field
          label={agent.plugin === "codebuddy" ? "读取 CodeBuddy 设置" : "读取 Claude 设置"}
          hint={`${agent.plugin === "codebuddy" ? SOURCES_LABEL.codebuddy : SOURCES_LABEL.claude}；保存后空闲会话重启生效。`}
        >
          <select value={sources ?? "default"} disabled={!!settingsDenied} title={settingsDenied} onChange={(e) => setSources(e.target.value === "default" ? null : e.target.value)}>
            {(agent.plugin === "codebuddy" ? codebuddySourcesFor(hubSubject(perspective)) : settingSourcesFor(hubSubject(perspective))).map((s) => (
              <option key={s.value} value={s.value}>
                {s.label}
              </option>
            ))}
          </select>
        </Field>
      )}
      {claudeLike && (
        <label className="field-check" title={settingsDenied} style={settingsDenied ? { opacity: 0.55 } : undefined}>
          <input type="checkbox" checked={hooks} disabled={!!settingsDenied} onChange={(e) => setHooks(e.target.checked)} />
          <span>允许 hooks（默认关闭）</span>
          <InfoTip text="允许运行设置文件中的自定义命令（不经中心审批）。" />
        </label>
      )}
      {/* The agent's own answer for dangerous actions, over the run's approvals (perm-hub). */}
      <div className="field">
        <span>权限（危险操作怎么处理）</span>
        <PermissionPicks
          value={permission}
          onChange={setPermission}
          plugin={agent.plugin}
          groupRef={permissionRef}
          radioName={`permission-${agent.id}`}
        />
      </div>
      <p className="muted small" style={{ margin: 0 }}>
        @{agent.name} · {agent.plugin}
        {agent.driver ? ` · ${agent.driver}` : ""} · 新的角色设定在下次开会话时生效；模型从下一轮起生效。
      </p>

      <ErrorBox error={error ?? plugins.error} />
      <div className="row">
        <button type="submit" className="primary" disabled={busy}>
          保存
        </button>
        <button type="button" className="ghost" onClick={() => onDone()}>
          取消
        </button>
        <div className="spacer" />
        <button
          type="button"
          className={`danger ${remove.armed ? "armed" : ""}`}
          disabled={busy}
          onClick={() =>
            remove.click(() =>
              api.deleteAgent(agent.id).then(
                () => onDone(),
                (err) => setError(errorText(err)),
              ),
            )
          }
        >
          {remove.armed ? `再点一次移除 @${agent.name}` : "移除"}
        </button>
      </div>
    </form>
  );
}

/**
 * Which of Claude Code's settings an agent loads (docs/tasks/DOGFOOD.md §6): presets of
 * `config.setting_sources`. With none, the hub still gives it the project's rules.
 */
const settingSourcesFor = (subject: string) => [
  { value: "default", label: "项目与本地（缺省）：仓库的 CLAUDE.md 与 .claude/" },
  { value: "user,project,local", label: `全部：再加 ${subject} ~/.claude 的个人设置与 hooks` },
  { value: "", label: "都不读：只用 CrossAgents 注入的项目规则（最可控）" },
];

/** CodeBuddy never reads CLAUDE.md, whichever it loads: the project's rules reach it from the hub. */
const codebuddySourcesFor = (subject: string) => [
  { value: "default", label: "项目与本地（缺省）：仓库里 CodeBuddy 自己的设置" },
  { value: "user,project,local", label: `全部：再加 ${subject} ~/.codebuddy 的个人设置与 hooks` },
  { value: "", label: "都不读：只用 CrossAgents 注入的项目规则（最可控）" },
];

const SOURCES_LABEL = {
  claude: "读取 CLAUDE.md、.claude/ 规则、hooks 与权限",
  codebuddy: "读取 hooks、权限等设置（项目规则总由中心注入）",
};

function settingSourcesOf(agent: Agent): string | null {
  const value = (agent.config as Record<string, unknown> | null)?.setting_sources;
  return typeof value === "string" ? value : null;
}

/** `config.allow_hooks` (SELF.md §B5): off unless someone turned it on for this agent. */
function allowHooksOf(agent: Agent): boolean {
  return (agent.config as Record<string, unknown> | null)?.allow_hooks === true;
}

/**
 * The plugin's models as a list; free text when it lists none or the value is not one of them.
 * Cursor hides its mode in the ID, so its rows show the base model while the value stays the
 * exact variant (`models` already holds one variant per base, the selected one when it is set).
 */
function ModelField({ value, models, plugin, onChange }: { value: string; models: string[]; plugin: string; onChange: (m: string) => void }) {
  const listed = !value || models.includes(value);
  return (
    <Field label="模型（背后的大脑）">
      {models.length && listed ? (
        <select value={value} onChange={(e) => onChange(e.target.value)}>
          {models.map((m) => (
            <option key={m} value={m}>
              {usesVariantReasoning(plugin) ? prettyModel(cursorMode(m).base) : m}
            </option>
          ))}
          <option value="">插件默认</option>
        </select>
      ) : (
        <input value={value} onChange={(e) => onChange(e.target.value)} placeholder="插件默认" />
      )}
    </Field>
  );
}
