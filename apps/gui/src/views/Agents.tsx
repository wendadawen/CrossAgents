import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import type { Agent } from "@bindings/Agent";
import type { AgentProfile } from "@bindings/AgentProfile";
import { api, errorText } from "../api";
import { checkIsRecent, lastCheckTip } from "../ui/selfCheck";
import { AVATAR_COLORS, Avatar, CopyCommand, ErrorBox, Field, InfoTip, VendorMark } from "../components";
import { recordInstallJobError, useInstallJobs, usePlugins, type InstallJobProgress } from "../hub";
import { useArmed } from "../parts";
import { AvatarChoice } from "./AvatarGallery";
import { prettyModel, vendorLabel } from "../lib/models";
import { cursorMode, reasoningModels, usesVariantReasoning } from "../lib/reasoning";
import { permissionOf, type PermissionChoice } from "../lib/permission";
import { useOperation } from "../lib/features";
import { hubSubject } from "../lib/perspective";
import { useHubPerspective } from "../lib/usePerspective";
import { PermissionPicks } from "../permissionPicks";
import { installBusy, installingLabel, installingOf, installRefusedText } from "../lib/installState";
import { MoreMenu, type MoreItem } from "../ui/MoreMenu";
import type { CliInfo } from "@bindings/CliInfo";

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
  const jobs = useInstallJobs();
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

  const plugin = (plugins.data ?? []).find((p) => p.name === pluginName);
  const cli = plugin?.cli;
  const activeJob = jobs[pluginName];
  const probing = !!cli?.probing;
  const selfChecking = !!cli?.self_checking;
  const detecting = asking || probing;

  useEffect(() => {
    if (activeJob) {
      setRefused((said) => (said?.plugin === pluginName ? undefined : said));
    }
  }, [activeJob, pluginName]);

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
      recordInstallJobError(job.plugin, job.action, errorText(err));
    }
  }

  return (
    <section className="settings-section">
      <div className="settings-head">
        <h2>CLI 引擎</h2>
      </div>
      <ErrorBox error={plugins.error ?? askError} />
      {!plugins.data && !plugins.error ? (
        <div className="setting-card">
          <div className="setting-line">
            <span className="setting-hint cli-one">正在检测 CLI…</span>
          </div>
        </div>
      ) : !cli || !plugin ? (
        <div className="setting-card">
          <div className="setting-line">
            <span className="setting-hint cli-one">这个服务不用装 CLI</span>
          </div>
        </div>
      ) : (
        <div className="setting-card">
          {(() => {
            const p = plugin;
            const job = jobs[p.name];
            const busy = installingOf(cli, job);
            const health = cliHealth(cli);
            const selfChecking = cli.self_checking || checking === p.name;
            const menu: MoreItem[] = [];
            if (cli.installed && cli.version && !cli.below_minimum) {
              menu.push({ key: "check", label: selfChecking ? "自检中…" : "立即自检", disabled: !!busy || selfChecking, onPick: () => selfCheck(p.name) });
            }
            if (cli.installed && cli.can_upgrade) {
              menu.push({
                key: "upgrade",
                label: "升级",
                disabled: !!busy || !!job,
                onPick: () => setConfirm({ plugin: p.name, action: "upgrade", argv: cli.upgrade_command ?? [], described_by: cli.described_by }),
              });
            }
            menu.push({ key: "detect", label: detecting ? "检测中…" : "重新检测", disabled: detecting, onPick: refresh });
            if (cli.docs) menu.push({ key: "docs", label: "文档", href: cli.docs });
            const canInstall = !cli.installed && !!cli.install_command;
            return (
              <div className="setting-line cli-line" key={p.name}>
                <div className="model-name">
                  <div className="setting-label cli-title">
                    <VendorMark plugin={p.name} size={16} />
                    <span className="cli-name">{vendorLabel(p.name)}</span>
                    {cli.installed && (
                      <span className="cli-version">{cli.probing ? "检测中…" : (cli.version ?? "版本未知")}</span>
                    )}
                    <span className={`cli-dot ${health.tone}`} role="img" aria-label={health.word} title={selfCheckTip(cli) ?? health.word} />
                  </div>
                </div>
                <div className="cli-actions">
                  {busy && !job && <span className="chip small">{installingLabel(busy)}…</span>}
                  {canInstall && !job && (
                    <button
                      type="button"
                      className="primary small"
                      disabled={!!busy}
                      onClick={() =>
                        setConfirm({ plugin: p.name, action: "install", argv: cli.install_command ?? [], described_by: cli.described_by })
                      }
                    >
                      安装
                    </button>
                  )}
                  {cli.installed && !hasAccounts && cli.version && !cli.below_minimum && !job && (
                    <button
                      type="button"
                      className="ghost small cli-check-btn"
                      disabled={!!busy || selfChecking}
                      onClick={() => selfCheck(p.name)}
                    >
                      {selfChecking ? "自检中…" : "自检"}
                    </button>
                  )}
                  <MoreMenu title={vendorLabel(p.name)} label={`${vendorLabel(p.name)} CLI 的更多操作`} items={menu} />
                </div>
                <SelfCheckStatus cli={cli} health={health} />
                {!cli.installed && !cli.install_command && cli.install_hint && <CopyCommand command={cli.install_hint} />}
                {job && <InstallProgress job={job} />}
                {refused?.plugin === p.name && <div className="cli-done">{refused.text}</div>}
                {checkError?.plugin === p.name && <div className="cli-done bad">{checkError.text}</div>}
                {job?.done?.ok && (
                  <div className="cli-done ok">{job.action === "install" ? "装好了，可以在下面添加账号" : "升级完成"}</div>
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

/** What a description says it came from, in words for the confirmation box. */
function describedBy(source?: string): string {
  if (!source || source === "built-in") return "内置描述";
  if (source === "config.toml") return "config.toml 里的覆盖";
  return source;
}

type Tone = "ok" | "warn" | "bad" | "off";

/**
 * The CLI's state as one dot and one word (docs/DESIGN.md §9.4): runs on this machine say more
 * than the series the driver was verified on.
 */
function cliHealth(cli: CliInfo): { tone: Tone; word: string } {
  if (!cli.installed) return { tone: "off", word: "没装" };
  if (cli.below_minimum) return { tone: "bad", word: "版本太旧" };
  if (cli.version_status === "protocol_failed") return { tone: "bad", word: "可能不兼容" };
  const check = cli.self_check_status;
  if (check && check !== "ok") return { tone: check === "protocol_failed" || check === "failed" ? "bad" : "warn", word: checkWord(check) };
  if (check === "ok" || cli.version_status === "known_good" || cli.version_status === "verified") return { tone: "ok", word: "可用" };
  if (cli.version_status === "untried" || cli.unverified) return { tone: "warn", word: "还没跑过" };
  return { tone: "ok", word: "可用" };
}

function checkWord(status: string): string {
  switch (status) {
    case "ok":
      return "自检通过";
    case "auth_required":
      return "未登录";
    case "quota_error":
      return "额度不足";
    case "network_error":
      return "网络受阻";
    case "protocol_failed":
      return "协议异常";
    default:
      return "自检失败";
  }
}

/** 「上次自检 · 3 小时前 · 自检通过 · 9.5s」, for the dot's hover tip. */
function selfCheckTip(cli: CliInfo): string | undefined {
  if (!cli.self_check_status) return undefined;
  const ms = cli.self_check_latency_ms != null ? `${(cli.self_check_latency_ms / 1000).toFixed(1)}s` : undefined;
  return lastCheckTip(cli.self_check_at, [checkWord(cli.self_check_status), cli.self_check_message, ms].filter(Boolean).join(" · "));
}

/** The one line under the name: the newest thing worth knowing, cut to fit. */
function SelfCheckStatus({ cli, health }: { cli: CliInfo; health: { tone: Tone; word: string } }) {
  let text: string | undefined;
  if (cli.self_checking) text = "正在自检…";
  else if (!cli.installed) text = cli.install_command ? "没装" : "没装，按下面的命令安装";
  else if (cli.below_minimum) text = `版本太旧，需 ${cli.min_version} 以上`;
  else if (cli.version_status === "protocol_failed")
    text = cli.last_good_version ? `可能不兼容 · 上一个可用版本 ${cli.last_good_version}` : "可能不兼容";
  else if (cli.self_check_status) {
    const ms = cli.self_check_latency_ms != null ? `${(cli.self_check_latency_ms / 1000).toFixed(1)}s` : undefined;
    const detail = [checkWord(cli.self_check_status), cli.self_check_message, ms].filter(Boolean).join(" · ");
    // An old result is no news: it is the dot's hover tip (selfCheckTip), not a line.
    if (!checkIsRecent(cli.self_check_at)) return null;
    text = detail;
  } else if (cli.version_status === "untried" || cli.unverified) text = "这个版本还没在这里跑过";
  else if (cli.installed_via === "npm") text = "npm 版已弃用，可运行 claude install 迁到原生安装";
  else text = CLI_SOURCE[cli.source ?? ""] ?? undefined;
  if (!text) return null;
  return <div className={`cli-check-result ${health.tone}`}>{text}</div>;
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
function InstallProgress({ job }: { job: InstallJobProgress }) {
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
        <Avatar agent={preview} size={44} />
        <div className="editor-face">
          <div className="row" style={{ gap: 8, alignItems: "flex-start" }}>
            <Field label="名字" hint={agent.name_source === "generated" ? "自动起的，可以改" : undefined}>
              <input value={name} onChange={(e) => setName(e.target.value)} maxLength={32} placeholder="Luna" />
            </Field>
            <Field label="备注">
              <input value={profile.title ?? ""} onChange={(e) => set({ title: e.target.value })} placeholder="可选，比如：管前端" />
            </Field>
            <Field label="头像" hint="emoji 或两个字母">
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

      <Field label="角色设定" hint="专长、语气或长期规则，不填也可；下次开会话时生效。">
        <textarea rows={3} value={profile.persona ?? ""} onChange={(e) => set({ persona: e.target.value })} placeholder="可选" />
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
        <span className="field-label">
          权限
          <InfoTip text="危险操作怎么处理" />
        </span>
        <PermissionPicks
          value={permission}
          onChange={setPermission}
          plugin={agent.plugin}
          groupRef={permissionRef}
          radioName={`permission-${agent.id}`}
        />
      </div>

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
    <Field label="模型" hint="从下一轮起生效">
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
