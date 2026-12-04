import { SettingRow } from "../../ui/SettingRow";
import { useCallback, useEffect, useState } from "react";
import type { CliInfo } from "@bindings/CliInfo";
import { errorText } from "../../lib/apiClient";
import {
  dismissInstallJob,
  installVendorPlugin,
  recordInstallJobError,
  refreshVendorPlugins,
  selfCheckVendorPlugin,
  upgradeVendorPlugin,
  useInstallJobs,
  type InstallJobProgress,
} from "./useVendorActions";
import { useVendorPlugins } from "./useVendorPlugins";
import { installBusy, installingLabel, installingOf, installRefusedText } from "../../lib/installState";
import { vendorLabel } from "../../lib/models";
import { AdaptiveSheet } from "../../ui/AdaptiveSheet";
import { DetailDisclosure } from "../../ui/DetailDisclosure";
import { ErrorBox, Icon, OneLine, VendorMark } from "../../ui";
import { CopyCommand } from "../../ui/CopyControls";
import { IconButton } from "../../ui/IconButton";
import { MoreMenu, type MoreItem } from "../../ui/Menu";
import { presentSelfCheck, selfCheckWord } from "../../ui/selfCheck";
import styles from "./Services.module.css";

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
  const plugins = useVendorPlugins();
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
      selfCheckVendorPlugin(plugin)
        .catch((err) => setCheckError({ plugin, text: errorText(err) }))
        .finally(() => {
          setChecking(undefined);
          reload();
        });
    },
    [reload],
  );

  const refresh = useCallback(() => {
    if (jobs[pluginName]?.done) dismissInstallJob(pluginName);
    setAsking(true);
    refreshVendorPlugins()
      .then(() => setAskError(undefined))
      .catch((err) => setAskError(errorText(err)))
      .finally(() => {
        setAsking(false);
        reload();
      });
  }, [jobs, pluginName, reload]);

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
    dismissInstallJob(job.plugin);
    try {
      if (job.action === "install") await installVendorPlugin(job.plugin);
      else await upgradeVendorPlugin(job.plugin);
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
          <SettingRow label="正在检测 CLI…" />
        </div>
      ) : !cli || !plugin ? (
        <div className="setting-card">
          <SettingRow label="这个服务不用装 CLI" />
        </div>
      ) : (
        <div className="setting-card">
          {(() => {
            const p = plugin;
            const job = jobs[p.name];
            const isInstalling = Boolean(job && !job.done);
            const busy = installingOf(cli, job);
            const health = cliHealth(cli);
            const selfChecking = cli.self_checking || checking === p.name;
            const check = presentSelfCheck({
              checking: selfChecking, status: cli.self_check_status, checkedAt: cli.self_check_at,
              message: cli.self_check_message, latencyMs: cli.self_check_latency_ms,
            });
            const triggerSelfCheck = () => {
              if (job?.done) dismissInstallJob(p.name);
              selfCheck(p.name);
            };
            const menu: MoreItem[] = [];
            if (cli.installed && cli.version && !cli.below_minimum) {
              menu.push({ key: "check", label: selfChecking ? "自检中…" : "立即自检", disabled: !!busy || selfChecking, onPick: triggerSelfCheck });
            }
            if (cli.installed && cli.can_upgrade) {
              menu.push({
                key: "upgrade",
                label: "升级",
                disabled: !!busy || isInstalling,
                onPick: () => {
                  if (job?.done) dismissInstallJob(p.name);
                  setConfirm({ plugin: p.name, action: "upgrade", argv: cli.upgrade_command ?? [], described_by: cli.described_by });
                },
              });
            }
            menu.push({ key: "detect", label: detecting ? "检测中…" : "重新检测", disabled: detecting, onPick: refresh });
            if (cli.docs) menu.push({ key: "docs", label: "文档", href: cli.docs });
            const canInstall = !cli.installed && !!cli.install_command;
            return (
              <div key={p.name}>
                <SettingRow
                  label={<>
                    <VendorMark plugin={p.name} size={16} />
                    <span>{vendorLabel(p.name)}</span>
                    {!check.line && check.detail && cli.installed && !cli.below_minimum && cli.version_status !== "protocol_failed" ? (
                      <DetailDisclosure mode="sheet" triggerClassName="ghost icon small" label={health.word}
                        summary={<span className={`cli-dot ${health.tone}`} aria-hidden="true" />} detail={[check.detail, CLI_SOURCE[cli.source ?? ""]].filter(Boolean).join("\n")} />
                    ) : (
                      <span className={`cli-dot ${health.tone}`} role="img" aria-label={health.word} title={[health.word, CLI_SOURCE[cli.source ?? ""]].filter(Boolean).join("\n")} />
                    )}
                  </>}
                  value={cli.installed ? { kind: "mono", text: cli.probing ? "检测中…" : cli.version ?? "版本未知" } : undefined}
                  control={<>
                    {busy && !isInstalling && <span className="chip small">{installingLabel(busy)}…</span>}
                    {canInstall && !isInstalling && (
                      <button
                        type="button"
                        className="primary small"
                        disabled={!!busy}
                        onClick={() => {
                          if (job?.done) dismissInstallJob(p.name);
                          setConfirm({ plugin: p.name, action: "install", argv: cli.install_command ?? [], described_by: cli.described_by });
                        }}
                      >
                        安装
                      </button>
                    )}
                    {cli.installed && !hasAccounts && cli.version && !cli.below_minimum && !isInstalling && (
                      <button
                        type="button"
                        className="ghost small cli-check-btn"
                        disabled={!!busy || selfChecking}
                        onClick={triggerSelfCheck}
                      >
                        {selfChecking ? "自检中…" : "自检"}
                      </button>
                    )}
                    <MoreMenu title={vendorLabel(p.name)} label={`${vendorLabel(p.name)} CLI 的更多操作`} items={menu} />
                  </>}
                />
                <div className="cli-details">
                  <SelfCheckStatus cli={cli} health={health} checking={selfChecking} check={check} />
                  {!cli.installed && !cli.install_command && cli.install_hint && <CopyCommand command={cli.install_hint} />}
                  {job && <InstallProgress job={job} />}
                  {refused?.plugin === p.name && <div className="cli-done">{refused.text}</div>}
                  {checkError?.plugin === p.name && (
                    <div className="cli-check-result bad">
                      <OneLine tone="danger" icon={<Icon name="info" size={13} />} title="自检失败">{checkError.text}</OneLine>
                    </div>
                  )}
                  {job?.done?.ok && (
                    <div className="cli-done ok">{job.action === "install" ? "装好了，可以在下面添加账号" : "升级完成"}</div>
                  )}
                </div>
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
 * The CLI's state as one dot and one word (docs/CLI-DRIVERS.md): runs on this machine say more
 * than the series the driver was verified on.
 */
function cliHealth(cli: CliInfo): { tone: Tone; word: string } {
  if (!cli.installed) return { tone: "off", word: "没装" };
  if (cli.below_minimum) return { tone: "bad", word: "版本太旧" };
  if (cli.version_status === "protocol_failed") return { tone: "bad", word: "可能不兼容" };
  const check = cli.self_check_status;
  if (check && check !== "ok") return { tone: check === "protocol_failed" || check === "failed" ? "bad" : "warn", word: selfCheckWord(check) };
  if (check === "ok" || cli.version_status === "known_good" || cli.version_status === "verified") return { tone: "ok", word: "可用" };
  if (cli.version_status === "untried" || cli.unverified) return { tone: "warn", word: "还没跑过" };
  return { tone: "ok", word: "可用" };
}

/** The one line under the name: the newest thing worth knowing, cut to fit. */
function SelfCheckStatus({ cli, health, checking, check }: {
  cli: CliInfo;
  health: { tone: Tone; word: string };
  checking: boolean;
  check: ReturnType<typeof presentSelfCheck>;
}) {
  let text: string | undefined;
  let detail: string | undefined;
  if (checking) text = check.line;
  else if (!cli.installed) text = cli.install_command ? "没装" : "没装，按下面的命令安装";
  else if (cli.below_minimum) text = `版本太旧，需 ${cli.min_version} 以上`;
  else if (cli.version_status === "protocol_failed") {
    text = "可能不兼容";
    detail = [cli.protocol_fail_message, cli.last_good_version && `上一个可用版本 ${cli.last_good_version}`, check.detail].filter(Boolean).join("\n");
  } else if (cli.self_check_status) {
    text = check.line;
    detail = check.detail;
  } else if (cli.version_status === "untried" || cli.unverified) text = "这个版本还没在这里跑过";
  else if (cli.installed_via === "npm") text = "npm 版已弃用，可运行 claude install 迁到原生安装";
  if (!checking && !detail && (!cli.installed || cli.below_minimum)) detail = check.detail;
  if (!text) return null;
  const tone = health.tone === "bad" ? "danger" : health.tone === "warn" ? "warn" : "ok";
  return (
    <div className={`cli-check-result ${health.tone}`}>
      {detail ? <OneLine tone={tone} icon={<Icon name="info" size={13} />} title={text}>{detail}</OneLine> : text}
    </div>
  );
}

/** The confirmation: the exact command, where its description came from, and a reminder. */
function InstallConfirm({ job, onCancel, onRun }: { job: Job; onCancel: () => void; onRun: () => void }) {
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
