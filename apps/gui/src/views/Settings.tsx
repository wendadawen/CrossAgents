// Settings, laid out like Codex's: sections on the left, one page of cards on the right.
// 个性化 is kept on this device (docs/tasks/V6-GUI.md §4.4); 模型 is kept by the hub, so every
// window and the hub's own picks (e.g. a worker's model) see the same list.
// 关于 shows both builds and the GUI's own update (src-tauri/src/updates.rs).

import { useEffect, useRef, useState, type ChangeEvent } from "react";
import { ArrowLeft, ChevronRight } from "lucide-react";
import type { EgressPolicy } from "@bindings/EgressPolicy";
import type { PluginInfo } from "@bindings/PluginInfo";
import { api, errorText } from "../api";
import type { UpdateMirrorConfig, UpdateMirrorMode } from "../bridge";
import { navigate, stepBack, useRoute } from "../router";
import { isImeEvent } from "../lib/ime";
import { avatarDataUrlFromFile } from "../avatarImages";
import { ChatAvatar } from "../ChatAvatar";
import { ErrorBox, FamilyMark, Icon, InfoTip, SettingLabel, VendorMark, type IconName } from "../components";
import { useConnectionStatus, useHubInfo, usePlugins } from "../hub";
import { useFeatureSupport } from "../lib/features";
import { useIsNarrow } from "../lib/layout";
import { buildTag } from "../lib/build";
import { setChatProfile, useChatProfile, type ChatProfile } from "../lib/chatProfile";
import { useUpdateState } from "../lib/updates";
import { groupModels, onlyModels, prettyModel, switchModels, vendorLabel } from "../lib/models";
import { cursorFamilies, usesVariantReasoning } from "../lib/reasoning";
import { exportPreferences, importPreferences, PREFERENCES_MAX_BYTES } from "../lib/preferencesTransfer";
import { formatAccountLabel } from "../lib/perspective";
import { useHubPerspective } from "../lib/usePerspective";
import { formatApkSize } from "../remote/androidUpdater";
import { FONTS, MODES, PAPERS, setTheme, useAppliedTheme, useTheme } from "../lib/theme";
import { AgentsPage } from "./Agents";
import { AvatarGallery } from "./AvatarGallery";
import { ConnectionPage } from "./Connection";
import { DevicesPage } from "./Devices";
import { prefetchQuota, useQuota } from "./Quota";

const PAGES: { key: string; label: string; icon: IconName; hint?: string }[] = [
  { key: "appearance", label: "个性化", icon: "settings" },
  {
    key: "models",
    label: "模型",
    icon: "brain",
    hint: "开启的模型会出现在会话与团队选择列表中，登录账号后自动同步。",
  },
  { key: "agents", label: "智能体", icon: "team" },
  {
    key: "connection",
    label: "连接",
    icon: "connection",
    hint: "管理连接方式，配对远程中心或开启本机共享。",
  },
  {
    key: "devices",
    label: "设备",
    icon: "device",
    hint: "管理中心与已配对设备，可改名、调整权限或吊销。",
  },
  { key: "about", label: "关于", icon: "info" },
];

export function SettingsView({ page }: { page?: string }) {
  // 设备 came after 0.2.6 (docs/API-AUTH.md §4), so it is never inferred from a version: a hub
  // that does not list it hides the entry, and one that answered its request 403 keeps the
  // entry greyed with the hub's message.
  const devices = useFeatureSupport("devices");
  // Kept while the hub has not answered, so opening 设置 → 设备 directly does not flash another
  // page; hidden as soon as the hub says it has no such entry.
  const pages = PAGES.filter((p) => p.key !== "devices" || !devices.known || devices.show);
  const current = pages.find((p) => p.key === page) ?? pages[0];
  const isNarrow = useIsNarrow();
  const route = useRoute();
  const isSubpage = Boolean(page);
  const activeKey = isNarrow && !isSubpage ? undefined : current.key;
  const connStatus = useConnectionStatus();

  // Warm quota when opening Settings so 模型's 出站网络策略 renders immediately with no jump.
  useEffect(() => {
    if (connStatus === "connected") prefetchQuota();
  }, [connStatus]);

  return (
    <>
      <div className="topbar">
        {isNarrow && isSubpage ? (
          <button
            type="button"
            className="ghost icon small ca-back-btn"
            onClick={() => stepBack(route)}
            aria-label="返回设置列表"
          >
            <ArrowLeft size={16} />
          </button>
        ) : null}
        <span className="title title-with-tip">
          {isNarrow && isSubpage ? (
            <>
              {current.label}
              {current.hint && <InfoTip text={current.hint} />}
            </>
          ) : (
            "设置"
          )}
        </span>
      </div>
      <div className="page">
        <div className="page-inner settings-layout">
          <nav className="settings-nav" aria-label="设置分类">
            {pages.map((p) => {
              const off = p.key === "devices" && devices.disabled;
              const isActive = p.key === activeKey;
              return (
                <button
                  key={p.key}
                  className={isActive ? "on" : ""}
                  aria-current={isActive ? "page" : undefined}
                  aria-disabled={off || undefined}
                  title={off ? devices.reason : undefined}
                  disabled={off}
                  onClick={() => navigate("settings", p.key)}
                >
                  <Icon name={p.icon} size={15} />
                  <span>{p.label}</span>
                  <ChevronRight size={14} className="settings-nav-chevron ca-only-narrow" aria-hidden="true" />
                </button>
              );
            })}
          </nav>
          <div className="settings">
            {(!isNarrow || !isSubpage) && (
              <h1 className="settings-title title-with-tip">
                {current.label}
                {current.hint && <InfoTip text={current.hint} />}
              </h1>
            )}
            {current.key === "models" ? <ModelsPage /> : current.key === "agents" ? <AgentsPage /> : current.key === "connection" ? <ConnectionPage /> : current.key === "devices" ? <DevicesPage /> : current.key === "about" ? <AboutPage /> : <AppearancePage />}
          </div>
        </div>
      </div>
    </>
  );
}

function AppearancePage() {
  const theme = useTheme();
  const dark = useAppliedTheme() === "dark";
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
        <div className="setting-line">
          <SettingLabel
            label="页面色调"
            hint={dark ? (theme.paper === "ink" ? "深色模式下墨色主按钮依然生效。" : "切回浅色时生效。") : "选择页面背景色调。"}
          />
          <div className="papers" role="radiogroup" aria-label="页面色调">
            {PAPERS.map((p) => (
              <button key={p.key} role="radio" aria-checked={theme.paper === p.key} className={`paper ${theme.paper === p.key ? "on" : ""}`} onClick={() => setTheme({ paper: p.key })} title={p.hint}>
                <span className="paper-swatch" style={{ background: p.swatch }}>
                  <span className="paper-card" style={p.card ? { background: p.card, borderColor: p.card } : undefined} />
                </span>
                {p.label}
              </button>
            ))}
          </div>
        </div>
        <div className="setting-line">
          <SettingLabel
            label="字体风格"
            hint="标准：系统默认无衬线；柔和：苹方 / MiSans；衬线：阅读体；代码始终等宽。"
          />
          <div className="segmented" role="radiogroup" aria-label="对话字体">
            {FONTS.map((f) => (
              <button
                key={f.key}
                role="radio"
                aria-checked={theme.font === f.key}
                className={theme.font === f.key ? "active" : ""}
                title={f.hint}
                onClick={() => setTheme({ font: f.key })}
              >
                {f.label}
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
        text = `${state.version} 已就绪，重启后更新（后台会话不中断）。`;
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
      ? "启动与每 4 小时自动检查，也可在托盘菜单手动检查。"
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

function AccountEgressCard() {
  const quota = useQuota();
  const perspective = useHubPerspective();
  const [busyId, setBusyId] = useState<string>();
  const [error, setError] = useState<string>();

  const accounts = (quota.data?.accounts ?? []).filter(
    ({ account }) =>
      account.provider === "claude" ||
      account.provider === "codex" ||
      account.egress !== undefined,
  );
  if (!accounts.length) return null;

  async function setPolicy(id: string, egress: EgressPolicy) {
    setBusyId(id);
    setError(undefined);
    try {
      await api.setAccountEgress(id, { egress });
      quota.reload();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusyId((cur) => (cur === id ? undefined : cur));
    }
  }

  return (
    <section className="settings-section">
      <div className="settings-head">
        <SettingLabel
          label="出站网络策略"
          hint="Claude / Codex 默认需检测到系统 HTTP 代理才启动；使用 TUN 透明代理或可直连网络时，可切为「允许直连与 TUN」。"
        />
      </div>
      <ErrorBox error={error} />
      <div className="setting-card">
        {accounts.map(({ account }) => {
          const effective: EgressPolicy =
            account.egress ??
            (account.provider === "claude" || account.provider === "codex"
              ? "proxy_only"
              : "allow_direct");
          const busy = busyId === account.id;
          const displayLabel = formatAccountLabel(account.label, account.id, perspective);
          return (
            <div key={account.id} className="setting-line egress-policy-line">
              <div className="row" style={{ gap: 8, minWidth: 0 }}>
                <VendorMark plugin={account.provider} size={15} />
                <div style={{ minWidth: 0 }}>
                  <div className="setting-label truncate" title={displayLabel}>{displayLabel}</div>
                  <div className="setting-hint mono">{account.id}</div>
                </div>
              </div>
              <div className="segmented small" role="group" aria-label={`${displayLabel} 出站策略`}>
                <button
                  type="button"
                  disabled={busy}
                  className={effective === "allow_direct" ? "active" : ""}
                  onClick={() => void setPolicy(account.id, "allow_direct")}
                >
                  允许直连/TUN
                </button>
                <button
                  type="button"
                  disabled={busy}
                  className={effective === "proxy_only" ? "active" : ""}
                  onClick={() => void setPolicy(account.id, "proxy_only")}
                >
                  仅系统代理
                </button>
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}

/** Per vendor, every model its logins can use, each with a switch for whether pickers list it. */
function ModelsPage() {
  const plugins = usePlugins();
  const [query, setQuery] = useState("");
  const list = (plugins.data ?? []).filter((p) => p.all_models.length > 0);
  return (
    <>
      <AccountEgressCard />
      <label className="settings-search">
        <Icon name="search" size={14} />
        <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="搜索模型" aria-label="搜索模型" />
      </label>
      {plugins.error && <ErrorBox error={plugins.error} />}
      {list.map((p) => (
        <VendorModels key={p.name} plugin={p} query={query.trim().toLowerCase()} onSaved={plugins.reload} />
      ))}
      {plugins.data && !list.length && <div className="muted">暂无可用模型，请先在「用量与额度」登录账号。</div>}
    </>
  );
}

/** Above this many models a vendor's list is grouped by family. */
const GROUP_FROM = 12;
/** Above this many, families with nothing on start folded. */
const FOLD_FROM = 20;

/** One line of the list: a model, or (Cursor) every variant of one base model. */
type ModelRows = { key: string; label: string; id: string; models: string[] };

function VendorModels({ plugin, query, onSaved }: { plugin: PluginInfo; query: string; onSaved: () => void }) {
  const [saved, setSaved] = useState<PluginInfo>();
  const [error, setError] = useState<string>();
  // Families the user opened or folded by hand; the rest follow the default.
  const [folds, setFolds] = useState<Record<string, boolean>>({});
  const p = saved && saved.name === plugin.name ? saved : plugin;
  const all = p.all_models;
  const on = new Set(p.models);
  const allOn = !p.shown;
  // Cursor and Antigravity offer every mode of a model as its own ID; list them as one line
  // per base model, turned on and off together (the hub still needs the exact variant IDs).
  const cursor = usesVariantReasoning(p.name);
  const rows: ModelRows[] = cursor
    ? cursorFamilies(all).map((f) => ({ key: f.base, label: prettyModel(f.base), id: f.base, models: f.variants }))
    : all.map((m) => ({ key: m, label: prettyModel(m), id: m, models: [m] }));
  const byKey = new Map(rows.map((r) => [r.key, r]));
  const matches = (m: string) => !query || m.toLowerCase().includes(query) || prettyModel(m).toLowerCase().includes(query);
  // A Cursor line matches through its base or any variant; the others through themselves.
  const matchesRow = (r: ModelRows) => matches(r.key) || r.models.some(matches);
  const checked = (r: ModelRows) => r.models.every((m) => on.has(m));
  const shown = rows.filter(matchesRow);
  const onRows = rows.filter(checked);

  /** `undefined` is a list that would leave nothing on, which is refused. */
  async function save(next: string[] | null | undefined) {
    setError(undefined);
    if (next === undefined) {
      setError("至少要留一个模型。");
      return;
    }
    try {
      setSaved(await api.setPluginModels(p.name, next));
      onSaved();
    } catch (err) {
      setError(errorText(err));
    }
  }

  const toggle = (r: ModelRows) => void save(switchModels(all, on, r.models, !checked(r)));

  if (query && !shown.length) return null;

  const offAmongShown = shown.filter((r) => !checked(r)).length;
  const onlyShown = shown.length === onRows.length && shown.every(checked);
  const families = (rows.length > GROUP_FROM ? groupModels(rows.map((r) => r.key)) : []).map((f) => ({ ...f, rows: f.models.map((k) => byKey.get(k)!) }));
  const grouped = families.length > 1;
  const row = (r: ModelRows) => (
    <ModelRow key={r.key} label={r.label} model={r.id} checked={checked(r)} last={checked(r) && onRows.length === 1} isDefault={r.models.includes(p.models[0])} onToggle={() => toggle(r)} />
  );

  return (
    <section className="settings-section">
      <div className="settings-head">
        <VendorMark plugin={p.name} size={16} />
        <h2 className="title-with-tip">
          {vendorLabel(p.name)}
          {p.models_pinned && (
            <InfoTip text={`列表已在 config.toml 的 [plugins.${p.name}] models 中固定，仅可在其中勾选。`} />
          )}
        </h2>
        <span className="chip">{cursor ? `${onRows.length} / ${rows.length}` : `${on.size} / ${all.length}`}</span>
        <span className="spacer" />
        {query ? (
          <>
            {offAmongShown > 0 && (
              <button className="ghost small" onClick={() => void save(switchModels(all, on, shown.flatMap((r) => r.models), true))} title="把搜到的模型都打开，其余不动">
                打开这 {shown.length} 个
              </button>
            )}
            {!onlyShown && (
              <button className="ghost small" onClick={() => void save(onlyModels(all, shown.flatMap((r) => r.models)))} title="只留搜到的模型，其余全部关闭">
                只留这 {shown.length} 个
              </button>
            )}
          </>
        ) : (
          <>
            {!allOn && (
              <button className="ghost small" onClick={() => void save(null)}>
                全部打开
              </button>
            )}
            {(cursor ? onRows.length > 1 : on.size > 1) && (
              <button className="ghost small" onClick={() => void save(cursor ? onlyModels(all, rows[0].models) : [p.models[0]])} title="只留第一个，再逐个打开想要的">
                只留第一个
              </button>
            )}
          </>
        )}
      </div>
      <ErrorBox error={error} />
      {grouped ? (
        <div className="setting-card model-families">
          {families.map((f) => {
            const visible = f.rows.filter(matchesRow);
            if (!visible.length) return null;
            const count = f.rows.filter(checked).length;
            const full = count === f.rows.length;
            const folded = query ? false : (folds[f.key] ?? (rows.length > FOLD_FROM && count === 0));
            const flip = () => setFolds((s) => ({ ...s, [f.key]: !folded }));
            return (
              <div key={f.key} className="model-family">
                <div className="model-family-head">
                  <button className="model-family-name" aria-expanded={!folded} onClick={flip} disabled={!!query}>
                    <Icon name={folded ? "chevronRight" : "chevron"} size={14} />
                    <FamilyMark familyKey={f.key} size={14} />
                    <span className="setting-label">{f.label}</span>
                    <span className={`chip small ${count ? "" : "muted"}`}>
                      {count} / {f.rows.length}
                    </span>
                  </button>
                  <button
                    role="switch"
                    aria-checked={full ? true : count ? "mixed" : false}
                    aria-label={`${full ? "关闭" : "打开"} ${f.label} 全部 ${f.rows.length} 个模型`}
                    className={`toggle ${full ? "on" : count ? "mixed" : ""}`}
                    title={full ? "整组关闭" : "整组打开"}
                    onClick={() => void save(switchModels(all, on, f.rows.flatMap((r) => r.models), !full))}
                  >
                    <span />
                  </button>
                </div>
                {!folded && <div className="model-grid">{visible.map(row)}</div>}
              </div>
            );
          })}
        </div>
      ) : (
        <div className="setting-card model-grid">{shown.map(row)}</div>
      )}
    </section>
  );
}

function ModelRow({ label, model, checked, last, isDefault, onToggle }: { label: string; model: string; checked: boolean; last: boolean; isDefault: boolean; onToggle: () => void }) {
  return (
    <div className="setting-line">
      <div className="model-name">
        <div className="setting-label">
          {label}
          {isDefault && <span className="chip small">默认</span>}
        </div>
        <div className="setting-hint mono">{model}</div>
      </div>
      <button
        role="switch"
        aria-checked={checked}
        aria-label={`${checked ? "关闭" : "打开"} ${model}`}
        className={`toggle ${checked ? "on" : ""}`}
        disabled={last}
        title={last ? "至少留一个" : undefined}
        onClick={onToggle}
      >
        <span />
      </button>
    </div>
  );
}
