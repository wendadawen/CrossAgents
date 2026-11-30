// Settings, laid out like Codex's: sections on the left, one page of cards on the right.
// 个性化 is kept on this device (docs/tasks/V6-GUI.md §4.4); 模型 is kept by the hub, so every
// window and the hub's own picks (e.g. a worker's model) see the same list.
// 关于 shows both builds and the GUI's own update (src-tauri/src/updates.rs).

import { Fragment, useEffect, useRef, useState, type ChangeEvent, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import { NarrowBackButton } from "../shell/BackButton";
import { api, errorText } from "../api";
import type { UpdateMirrorConfig, UpdateMirrorMode } from "../bridge";
import { navigate, stepBack, useRoute } from "../router";
import { isImeEvent } from "../lib/ime";
import { avatarDataUrlFromFile } from "../avatarImages";
import { ChatAvatar } from "../ChatAvatar";
import { ErrorBox, SettingLabel, type IconName } from "../components";
import { useConnectionStatus, useHubInfo, usePlugins, useSharedHubResource, useSharedNetwork } from "../hub";
import { useRemoteSnapshot } from "../lib/useRemoteSnapshot";
import { useFeatureSupport } from "../lib/features";
import { useIsNarrow } from "../lib/layout";
import { buildTag } from "../lib/build";
import { setChatProfile, useChatProfile, type ChatProfile } from "../lib/chatProfile";
import { useUpdateState } from "../lib/updates";
import { exportPreferences, importPreferences, PREFERENCES_MAX_BYTES } from "../lib/preferencesTransfer";
import { formatApkSize } from "../remote/androidUpdater";
import { MODES, setTheme, useTheme } from "../lib/theme";
import { AvatarGallery } from "./AvatarGallery";
import { ConnectionPage } from "./Connection";
import { DevicesPage } from "./Devices";
import { NetworkPage } from "./Network";
import { ServicesPage } from "./Services";
import { QuotaSection } from "./Quota";
import { GitView } from "./Git";
import { ExpertiseView } from "./Expertise";
import { LessonsView } from "./Lessons/Lessons";
import { NodesView } from "./NodesView";
import { NotesPage } from "../features/settings";
import { ExtensionsView } from "../extensions/page/Extensions";
import { ExtensionDetail } from "../extensions/page/Detail";
import "../usage.css";

/** `tool` pages sit under the line in the list: what used to be the separate 工具 pages. */
const PAGES: { key: string; label: string; icon?: IconName; hint?: string; tool?: boolean }[] = [
  { key: "appearance", label: "个性化", icon: "settings" },
  {
    key: "services",
    label: "AI 服务",
    icon: "brain",
    hint: "按厂商管理 CLI 引擎、账号登录与可用模型。",
  },
  {
    key: "network",
    label: "网络",
    icon: "globe",
    hint: "统一配置默认代理、防国内 IP 保护与各账号代理和出口 IP。",
  },
  {
    key: "connection",
    label: "连接",
    icon: "connection",
    hint: "管理连接方式，配对远程中心、开启本机共享或接入外部客户端。",
  },
  {
    key: "devices",
    label: "设备",
    icon: "device",
    hint: "管理中心与已配对设备，可改名、调整权限或吊销。",
  },
  { key: "about", label: "关于", icon: "info" },
  { key: "usage", label: "用量", hint: "各账号还剩多少额度、什么时候重置。", tool: true },
  { key: "git", label: "Git", hint: "项目仓库的分支、提交图和提交详情（只读）。", tool: true },
  { key: "expertise", label: "偏好", hint: "个人与项目的专长档案。", tool: true },
  { key: "lessons", label: "经验", hint: "项目的排障记录。", tool: true },
  { key: "notes", label: "团队笔记", hint: "agent 们共享的备忘，只读。", tool: true },
  { key: "extensions", label: "扩展", hint: "管理扩展：批准新版本、启用或停用。", tool: true },
  { key: "nodes", label: "节点", hint: "中心与已接入节点，浏览它们的目录。", tool: true },
];

/**
 * `page` is the section (`#/settings/<page>`), `rest` what follows it (a project for Git, an
 * extension for 扩展). `children` replaces the section's body: an extension's own page.
 */
export function SettingsView({ page, rest = [], children }: { page?: string; rest?: string[]; children?: ReactNode }) {
  // 设备 came after 0.2.6 (docs/API-AUTH.md §4), so it is never inferred from a version: a hub
  // that does not list it hides the entry, and one that answered its request 403 keeps the
  // entry greyed with the hub's message.
  const devices = useFeatureSupport("devices");
  const git = useFeatureSupport("git");
  const lessons = useFeatureSupport("lessons");
  // Kept while the hub has not answered, so opening 设置 → 设备 directly does not flash another
  // page; hidden as soon as the hub says it has no such entry.
  const hidden = (f: { known: boolean; show: boolean; disabled: boolean }) => f.known && (!f.show || f.disabled);
  const pages = PAGES.filter((p) => (p.key !== "devices" || !devices.known || devices.show) && (p.key !== "git" || !hidden(git)) && (p.key !== "lessons" || !hidden(lessons)));
  const normalizedPage = page === "models" || page === "agents" ? "services" : page;
  const current = pages.find((p) => p.key === normalizedPage) ?? pages[0];
  const isNarrow = useIsNarrow();
  const route = useRoute();
  const isSubpage = Boolean(page);
  const activeKey = isNarrow && !isSubpage ? undefined : current.key;
  const plugins = usePlugins();
  // The phone list's right-hand values: only facts that are cheap and certain.
  const serviceCount = (plugins.data ?? []).filter((p) => p.name !== "external" && (p.cli || p.all_models.length > 0)).length;
  // Every row says where it stands now; nothing when it is not known yet.
  const network = useSharedNetwork();
  const remote = useRemoteSnapshot();
  const deviceList = useSharedHubResource(
    isNarrow && devices.show && !devices.disabled ? "devices" : null,
    () => api.listDevices().then((r) => r.devices),
    (e) => e.type === "device.created" || e.type === "device.updated" || e.type === "device.revoked",
  );
  const liveDevices = deviceList.data?.filter((d) => !d.revoked_at).length;
  const valueOf = (key: string): string | undefined => {
    switch (key) {
      case "services":
        return serviceCount ? `${serviceCount} 个` : undefined;
      case "network":
        return network.data ? (network.data.default_proxy ? "代理已开" : "直连") : undefined;
      case "connection":
        // A phone reaches a hub by pairing: that hub's host. The desktop app is its own hub.
        return remote ? remote.pairing?.host || undefined : "本机";
      case "devices":
        return liveDevices ? `${liveDevices} 台` : undefined;
      case "about":
        return __BUILD__.version;
    }
    return undefined;
  };

  return (
    <>
      {isNarrow && (
        <div className="topbar ca-pg-phhead">
          <NarrowBackButton onClick={() => stepBack(route)} label={isSubpage ? "返回设置" : "返回对话列表"} />
          <h1 className="title" title={isSubpage ? current.hint : undefined}>
            {isSubpage ? current.label : "设置"}
          </h1>
        </div>
      )}
      <div className="page ca-set">
        <div className="page-inner settings-layout">
          <nav className="settings-nav" aria-label="设置分类">
            {pages.map((p, i) => {
              const off = p.key === "devices" && devices.disabled;
              const isActive = p.key === activeKey;
              const value = isNarrow ? valueOf(p.key) : undefined;
              return (
                <Fragment key={p.key}>
                  {p.tool && !pages[i - 1]?.tool && <div className="ca-set-nav-sep" role="separator" />}
                  <button
                    className={isActive ? "on" : ""}
                    aria-current={isActive ? "page" : undefined}
                    aria-disabled={off || undefined}
                    title={off ? devices.reason : p.hint}
                    disabled={off}
                    onClick={() => navigate("settings", p.key)}
                  >
                    <span className="ca-set-nav-label">{p.label}</span>
                    {value && <span className="ca-set-nav-value">{value}</span>}
                    <ChevronRight size={16} className="settings-nav-chevron ca-only-narrow" aria-hidden="true" />
                  </button>
                </Fragment>
              );
            })}
          </nav>
          <div className="settings">
            {!isNarrow && (
              <h1 className="ca-pg-title" title={current.hint}>
                {current.label}
              </h1>
            )}
            {children ?? <SettingsBody page={current.key} rest={rest} />}
          </div>
        </div>
      </div>
    </>
  );
}

function SettingsBody({ page, rest }: { page: string; rest: string[] }) {
  switch (page) {
    case "services":
      return <ServicesPage />;
    case "network":
      return <NetworkPage />;
    case "connection":
      return <ConnectionPage />;
    case "devices":
      return <DevicesPage />;
    case "about":
      return <AboutPage />;
    case "usage":
      return <QuotaSection />;
    case "git":
      return <GitView path={rest[0]} />;
    case "expertise":
      return <ExpertiseView />;
    case "lessons":
      return <LessonsView />;
    case "notes":
      return <NotesPage />;
    case "extensions":
      return rest[0] ? <ExtensionDetail name={rest[0]} /> : <ExtensionsView />;
    case "nodes":
      return <NodesView />;
    default:
      return <AppearancePage />;
  }
}

function AppearancePage() {
  const theme = useTheme();
  return (
    <section className="settings-section">
      <ChatProfileSettings />
      <div className="setting-card">
        <div className="setting-line">
          <SettingLabel label="主题" hint="跟随系统时自动切换深浅色。" />
          <div className="segmented" role="radiogroup" aria-label="主题">
            {MODES.map((m) => (
              <button key={m.key} role="radio" aria-checked={theme.mode === m.key} className={theme.mode === m.key ? "active" : ""} onClick={() => setTheme({ mode: m.key })}>
                {m.label}
              </button>
            ))}
          </div>
        </div>
      </div>
      <AvatarGallery />
      <PreferencesTransfer />
    </section>
  );
}

function PreferencesTransfer() {
  const picker = useRef<HTMLInputElement>(null);
  const [error, setError] = useState<string>();
  function download() {
    try {
      const url = URL.createObjectURL(new Blob([exportPreferences(localStorage)], { type: "application/json" }));
      const link = document.createElement("a");
      link.href = url;
      link.download = "CrossAgents-个性化设置.json";
      link.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      setError(undefined);
    } catch {
      setError("无法导出这台设备的设置。");
    }
  }

  async function upload(event: ChangeEvent<HTMLInputElement>) {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    try {
      if (file.size > PREFERENCES_MAX_BYTES) throw new Error("设置文件超过 2 MiB");
      importPreferences(await file.text(), localStorage);
      location.reload();
    } catch (err) {
      setError(`导入失败。${errorText(err)}`);
    }
  }

  return (
    <div className="setting-card">
      <div className="setting-line">
        <SettingLabel label="迁移个性化设置" hint="导出或导入本机主题、资料和布局。" />
        <div className="row">
          <button type="button" onClick={download}>导出设置</button>
          <button type="button" onClick={() => picker.current?.click()}>导入设置</button>
          <input ref={picker} type="file" accept=".json,application/json" hidden onChange={upload} />
        </div>
      </div>
      <ErrorBox error={error} />
    </div>
  );
}

function ChatProfileSettings() {
  const profile = useChatProfile();
  const fileInput = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  function save(patch: Partial<ChatProfile>) {
    setError(undefined);
    void setChatProfile(patch).catch((err) => {
      setError(`头像/昵称已保存在本机，但同步到中心失败：${errorText(err)}`);
    });
  }

  async function chooseImage(event: ChangeEvent<HTMLInputElement>) {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    setBusy(true);
    setError(undefined);
    try {
      const dataUrl = await avatarDataUrlFromFile(file);
      await setChatProfile({ avatar: dataUrl });
    } catch (err) {
      setError(`无法保存头像：${errorText(err)}`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="setting-card chat-profile-card">
      <div className="setting-line">
        <div className="chat-profile-identity">
          <ChatAvatar image={profile.avatar} size={44} />
          <SettingLabel label="我的聊天资料" hint="自动同步到中心与其他设备。" />
        </div>
        <div className="row chat-profile-actions">
          <button type="button" disabled={busy} onClick={() => fileInput.current?.click()}>{busy ? "正在读取…" : "选择头像"}</button>
          {profile.avatar && <button type="button" className="ghost" disabled={busy} onClick={() => save({ avatar: null })}>恢复默认</button>}
          <input ref={fileInput} type="file" accept="image/png,image/jpeg,image/webp" hidden onChange={chooseImage} />
        </div>
      </div>
      <div className="setting-line">
        <label htmlFor="chat-profile-name" className="setting-label">聊天昵称</label>
        <input id="chat-profile-name" value={profile.name} onChange={(event) => save({ name: event.target.value })} maxLength={32} placeholder="我" />
      </div>
      <div className="setting-line">
        <div className="setting-label">聊天显示</div>
        <div className="segmented" role="group" aria-label="聊天显示">
          <button type="button" aria-pressed={profile.showAvatars} className={profile.showAvatars ? "active" : ""} onClick={() => save({ showAvatars: true })}>显示头像</button>
          <button type="button" aria-pressed={!profile.showAvatars} className={!profile.showAvatars ? "active" : ""} onClick={() => save({ showAvatars: false })}>只看消息</button>
        </div>
      </div>
      <ErrorBox error={error} />
    </div>
  );
}

/** What this window and the hub were built from, and the GUI's own update. */
function AboutPage() {
  const status = useConnectionStatus();
  const hub = useHubInfo().data;
  const page = __BUILD__;
  return (
    <section className="settings-section">
      <div className="setting-card">
        <div className="setting-line">
          <SettingLabel label="界面" hint="当前客户端版本" />
          <span className="mono">
            {buildTag(page)}
            {page.dev && <span className="chip small">dev</span>}
          </span>
        </div>
        <div className="setting-line">
          <div>
            <div className="setting-label">hub</div>
            <div className="setting-hint mono">{hub ? hub.home : status === "connected" ? "…" : "未连接"}</div>
          </div>
          {hub && (
            <span className="mono">
              {buildTag(hub)}
              {hub.debug && <span className="chip small">dev</span>}
            </span>
          )}
        </div>
      </div>
      <UpdateCard />
    </section>
  );
}

/** Checks for, downloads and installs a newer GUI; the next launch then upgrades the local hub. */
function UpdateCard() {
  const bridge = window.crossagents?.updates;
  const isAndroid = window.crossagents?.remoteClient?.platform === "android";
  const [state, setState] = useUpdateState();
  const [installError, setInstallError] = useState<string>();
  const [mirrorCfg, setMirrorCfg] = useState<UpdateMirrorConfig>();
  const [customDraft, setCustomDraft] = useState("");
  const [mirrorSaving, setMirrorSaving] = useState(false);
  const [mirrorError, setMirrorError] = useState<string>();
  const [autoInstall, setAutoInstall] = useState<boolean>();

  useEffect(() => {
    if (!bridge?.getAutoInstall) return;
    let live = true;
    void bridge.getAutoInstall().then((on) => live && setAutoInstall(on), () => {});
    return () => {
      live = false;
    };
  }, [bridge]);

  useEffect(() => {
    if (!bridge?.getMirrorConfig) return;
    let live = true;
    void bridge.getMirrorConfig().then(
      (cfg) => {
        if (!live) return;
        setMirrorCfg(cfg);
        setCustomDraft(cfg.customUrl);
      },
      () => {},
    );
    return () => {
      live = false;
    };
  }, [bridge]);

  if (state === undefined) return null;
  const at = (iso: string) => new Date(iso).toLocaleString("zh-CN", { hour12: false });
  const triggerInstall = () => {
    setInstallError(undefined);
    void Promise.resolve(bridge?.install()).catch((err) => {
      setInstallError(err instanceof Error ? err.message : String(err));
    });
  };
  let text: string;
  let action: { label: string; run: () => void; primary?: boolean } | undefined;
  const check = {
    label: "检查更新",
    run: () => void bridge?.check().then((next) => next && setState(next), () => {}),
  };
  const saveMirror = async (mode: UpdateMirrorMode, url: string) => {
    if (!bridge?.setMirrorConfig) return;
    setMirrorSaving(true);
    setMirrorError(undefined);
    try {
      const next = await bridge.setMirrorConfig(mode, url);
      setMirrorCfg(next);
      setCustomDraft(next.customUrl);
    } catch (err) {
      setMirrorError(err instanceof Error ? err.message : String(err));
    } finally {
      setMirrorSaving(false);
    }
  };
  switch (state?.state) {
    case "manual":
      text = state.reason;
      break;
    case undefined:
      text = "开发版与网页版不支持自动更新。";
      break;
    case "idle":
      text = "尚未检查。";
      action = check;
      break;
    case "checking":
      text = "正在检查…";
      break;
    case "latest":
      text = `已是最新版本（${at(state.checked_at)} 检查）。`;
      action = check;
      break;
    case "available": {
      const sizeText = formatApkSize(state.size);
      text = `发现新版本 v${state.version}${sizeText ? `（${sizeText}）` : ""}。`;
      action = {
        label: "立即更新",
        run: () => (bridge?.download ? bridge.download() : triggerInstall()),
        primary: true,
      };
      break;
    }
    case "downloading":
      text = isAndroid
        ? `正在下载 v${state.version}（${state.percent}%）…`
        : `发现 ${state.version}，正在后台下载（${state.percent}%）…`;
      break;
    case "installing":
      text = `正在安装 v${state.version}，即将重启…`;
      break;
    case "ready":
      if (isAndroid) {
        text = state.permission_needed
          ? "请允许安装未知来源应用，返回后自动继续。"
          : `v${state.version} 已下载，点击即可安装。`;
        action = {
          label: state.permission_needed ? "去开启权限" : "立即安装",
          run: triggerInstall,
          primary: true,
        };
      } else {
        text = typeof state.restart_in === "number"
          ? `${state.version} 将在 ${state.restart_in} 秒后重启安装（后台会话不中断）。`
          : autoInstall
            ? `${state.version} 已就绪，空闲时自动重启安装（后台会话不中断）。`
            : `${state.version} 已就绪，重启后更新（后台会话不中断）。`;
        action = { label: "重启并安装", run: triggerInstall, primary: true };
      }
      break;
    case "error":
      text = `更新出错（${at(state.checked_at)}）：${state.message}`;
      action = { label: "重试", run: check.run };
      break;
  }
  const updateHint = isAndroid
    ? "启动时自动检查更新，点击即可下载安装。"
    : state && state.state !== "manual"
      ? "启动时与每 20 分钟自动检查，也可在托盘菜单手动检查。"
      : undefined;
  return (
    <div className="setting-card">
      <div className="setting-line">
        <div>
          <SettingLabel
            label="更新"
            hint={updateHint}
          />
          <div className="setting-hint">{installError || text}</div>
        </div>
        {action && (
          <button className={action.primary ? "primary small" : "ghost small"} onClick={action.run}>
            {action.label}
          </button>
        )}
      </div>
      {autoInstall !== undefined && bridge?.setAutoInstall && state !== null && state.state !== "manual" && (
        <div className="setting-line">
          <SettingLabel
            label="自动安装更新"
            hint="下载好后，在你几分钟没有操作时自动重启安装，退出应用时也会安装。"
          />
          <button
            type="button"
            role="switch"
            aria-checked={autoInstall}
            aria-label="自动安装更新"
            className={`toggle${autoInstall ? " on" : ""}`}
            onClick={() => {
              const next = !autoInstall;
              setAutoInstall(next);
              void bridge.setAutoInstall?.(next).then(setAutoInstall, () => setAutoInstall(!next));
            }}
          >
            <span />
          </button>
        </div>
      )}
      {mirrorCfg && bridge?.setMirrorConfig && state !== null && state.state !== "manual" && (
        <div className="setting-line" style={{ flexWrap: "wrap", alignItems: "flex-start" }}>
          <div style={{ flex: "1 1 200px", minWidth: 0 }}>
            <SettingLabel
              label="下载加速"
              hint="优先通过国内镜像加速，失败自动回退 GitHub；安装包仍经签名/校验验证。"
            />
            {mirrorCfg.mode === "custom" && (
              <div className="row" style={{ gap: 6, marginTop: 8, flexWrap: "wrap" }}>
                <input
                  value={customDraft}
                  onChange={(e) => setCustomDraft(e.target.value)}
                  placeholder="https://镜像域名/"
                  style={{ flex: "1 1 180px", minWidth: 0 }}
                  disabled={mirrorSaving}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !isImeEvent(e)) {
                      e.preventDefault();
                      void saveMirror("custom", customDraft);
                    }
                  }}
                />
                <button
                  type="button"
                  className="ghost small"
                  disabled={mirrorSaving || !customDraft.trim()}
                  onClick={() => void saveMirror("custom", customDraft)}
                >
                  {mirrorSaving ? "保存中…" : "保存"}
                </button>
              </div>
            )}
            {mirrorError && <div className="setting-hint danger">{mirrorError}</div>}
          </div>
          <select
            value={mirrorCfg.mode}
            disabled={mirrorSaving}
            style={{ width: "auto", flexShrink: 0, fontSize: 12.5 }}
            aria-label="更新下载加速模式"
            onChange={(e) => {
              const nextMode = e.target.value as UpdateMirrorMode;
              if (nextMode === "custom" && !customDraft.trim()) {
                setMirrorError(undefined);
                setMirrorCfg({ ...mirrorCfg, mode: "custom" });
                return;
              }
              void saveMirror(nextMode, customDraft);
            }}
          >
            <option value="auto">自动加速（国内镜像优先）</option>
            <option value="direct">直连 GitHub</option>
            <option value="custom">自定义镜像</option>
          </select>
        </div>
      )}
    </div>
  );
}
