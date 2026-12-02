// Settings, laid out like Claude's and macOS System Settings': grouped sections on the left, one
// page of cards on the right; on a phone the groups are inset rounded lists and a section is a page
// of its own. The frame's look is Settings.module.css.
// 个性化 is kept on this device; 模型 is kept by the hub, so every
// window and the hub's own picks (e.g. a worker's model) see the same list.
// 关于 shows both builds and the GUI's own update (src-tauri/src/updates.rs).

import { useEffect, useRef, useState, type ChangeEvent, type PointerEvent as ReactPointerEvent } from "react";
import {
  Bot,
  Cable,
  ChevronRight,
  Gauge,
  GitBranch,
  Globe,
  Info,
  MonitorSmartphone,
  NotebookPen,
  Palette,
  PanelLeftClose,
  PanelLeftOpen,
  Server,
  type LucideIcon,
} from "lucide-react";
import { NarrowBackButton } from "../shell/BackButton";
import { api, errorText } from "../api";
import { navigate, stepBack, useRoute } from "../router";
import { ErrorBox, SettingLabel } from "../ui";
import { usePlugins, useSharedNetwork } from "../hub";
import { useSharedHubResource } from "../hubCacheStore";
import { useHosts } from "../lib/useHosts";
import { useFeatureSupport } from "../lib/features";
import { useIsNarrow } from "../lib/layout";
import { exportPreferences, importPreferences, PREFERENCES_MAX_BYTES } from "../lib/preferencesTransfer";
import { MODES, setTheme, useTheme } from "../lib/theme";
import { ConnectionPage } from "./Connection";
import { DevicesPage } from "./Devices";
import { NetworkPage } from "./Network";
import { ServicesPage } from "./Services";
import { QuotaSection } from "./Quota";
import { GitView } from "./Git";
import { AboutPage } from "./settings/AboutPage";
import { HubPage, NotesPage } from "../features/settings";
import styles from "./Settings.module.css";
import "../usage.css";

type Page = { key: string; label: string; icon: LucideIcon; hint?: string };

/** The list's groups: core daily settings, connectivity/machines, and workspace tools. */
const GROUPS: { key: string; label: string; pages: Page[] }[] = [
  {
    key: "core",
    label: "常用",
    pages: [
      { key: "appearance", label: "个性化", icon: Palette },
      { key: "services", label: "AI 服务", icon: Bot, hint: "按厂商管理 CLI 引擎、账号登录与可用模型。" },
      { key: "usage", label: "用量", icon: Gauge, hint: "各账号还剩多少额度、什么时候重置。" },
      { key: "network", label: "代理", icon: Globe, hint: "统一配置默认代理、防国内 IP 保护与各账号代理和出口 IP。" },
    ],
  },
  {
    key: "connect",
    label: "连接与机器",
    pages: [
      { key: "connection", label: "主机与连接", icon: Cable, hint: "管理已配对主机，或共享本机供其他设备连接。" },
      { key: "devices", label: "设备", icon: MonitorSmartphone, hint: "管理当前主机与已配对设备，可改名、调整权限或吊销。" },
      { key: "hub", label: "Hub", icon: Server, hint: "本机后台 Hub：状态、启停、重启换新、日志。" },
    ],
  },
  {
    key: "workspace",
    label: "工作区",
    pages: [
      { key: "git", label: "Git", icon: GitBranch, hint: "项目仓库的分支、提交图和提交详情（只读）。" },
      { key: "notes", label: "团队笔记", icon: NotebookPen, hint: "agent 们共享的备忘，只读。" },
      { key: "about", label: "关于", icon: Info },
    ],
  },
];

const NAV_WIDTH_KEY = "crossagents.settings.navWidth";
const NAV_COLLAPSED_KEY = "crossagents.settings.navCollapsed";
const NAV_MIN = 160;
const NAV_MAX = 300;
const readNavWidth = (): number | null => {
  try {
    const n = Number(localStorage.getItem(NAV_WIDTH_KEY));
    return Number.isFinite(n) && n >= NAV_MIN && n <= NAV_MAX ? n : null;
  } catch { return null; }
};
const readNavCollapsed = (): boolean => {
  try { return localStorage.getItem(NAV_COLLAPSED_KEY) === "1"; } catch { return false; }
};

/**
 * `page` is the section (`#/settings/<page>`), `rest` what follows it (a project for Git).
 */
export function SettingsView({ page, rest = [] }: { page?: string; rest?: string[] }) {
  // 设备 came after 0.2.6 (docs/SECURITY-MODEL.md), so it is never inferred from a version: a hub
  // that does not list it hides the entry, and one that answered its request 403 keeps the
  // entry greyed with the hub's message.
  const devices = useFeatureSupport("devices");
  const git = useFeatureSupport("git");
  // Kept while the hub has not answered, so opening 设置 → 设备 directly does not flash another
  // page; hidden as soon as the hub says it has no such entry.
  const hidden = (f: { known: boolean; show: boolean; disabled: boolean }) => f.known && (!f.show || f.disabled);
  const shown = (p: Page) => (p.key !== "devices" || !devices.known || devices.show) && (p.key !== "git" || !hidden(git));
  const groups = GROUPS.map((g) => ({ ...g, pages: g.pages.filter(shown) }));
  const pages = groups.flatMap((g) => g.pages);
  const routePage = page === "models" || page === "agents" ? "services" : page;
  const normalizedPage = routePage === "proxy" ? "network" : routePage === "nodes" ? "connection" : routePage;
  const current = pages.find((p) => p.key === normalizedPage) ?? pages[0];
  const isNarrow = useIsNarrow();
  const isWide = current.key === "git";
  const [navCollapsed, setNavCollapsed] = useState(readNavCollapsed);
  const [navWidth, setNavWidth] = useState<number | null>(readNavWidth);
  const layoutRef = useRef<HTMLDivElement>(null);
  const navRef = useRef<HTMLElement>(null);
  const route = useRoute();
  const isSubpage = Boolean(page);
  const activeKey = isNarrow && !isSubpage ? undefined : current.key;

  const setCollapsed = (next: boolean) => {
    setNavCollapsed(next);
    try { localStorage.setItem(NAV_COLLAPSED_KEY, next ? "1" : "0"); } catch { /* ignore */ }
  };
  const saveNavWidth = (w: number | null) => {
    setNavWidth(w);
    try {
      if (w === null) localStorage.removeItem(NAV_WIDTH_KEY);
      else localStorage.setItem(NAV_WIDTH_KEY, String(Math.round(w)));
    } catch { /* ignore */ }
  };
  useEffect(() => {
    const el = layoutRef.current;
    if (!el) return;
    if (isNarrow || navCollapsed || navWidth === null) el.style.removeProperty("--settings-nav-width");
    else el.style.setProperty("--settings-nav-width", `${navWidth}px`);
  }, [isNarrow, navCollapsed, navWidth]);

  const onNavResizeDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    const navEl = navRef.current;
    if (!navEl || e.button !== 0) return;
    e.preventDefault();
    const left = navEl.getBoundingClientRect().left;
    document.body.classList.add("col-resizing");
    const move = (ev: PointerEvent) => {
      saveNavWidth(Math.min(NAV_MAX, Math.max(NAV_MIN, ev.clientX - left)));
    };
    const up = () => {
      document.body.classList.remove("col-resizing");
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };
  const plugins = usePlugins();
  // The phone list's right-hand values: only facts that are cheap and certain.
  const serviceCount = (plugins.data ?? []).filter((p) => p.name !== "external" && (p.cli || p.all_models.length > 0)).length;
  // Every row says where it stands now; nothing when it is not known yet.
  const network = useSharedNetwork();
  const { hosts, activeHost, isMultiHost } = useHosts();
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
        return network.data
          ? network.data.default_exit
            ? network.data.default_exit.via_proxy
              ? "经代理"
              : "无代理"
            : network.data.default_proxy === "direct"
              ? "无代理"
              : network.data.default_proxy
                ? "经代理"
                : "跟随系统"
          : undefined;
      case "connection":
        return activeHost ? (hosts.length > 1 ? `${activeHost.name} · ${hosts.length} 台` : activeHost.name) : undefined;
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
        <div className={`topbar ca-pg-phhead ${styles.phHead}`}>
          <NarrowBackButton onClick={() => stepBack(route)} label={isSubpage ? "返回设置" : "返回对话列表"} />
          <h1 className="title" title={isSubpage ? current.hint : undefined}>{isSubpage ? current.label : "设置"}</h1>
        </div>
      )}
      {/* Below 720 the list and the section are two pages: `sub` says which one shows. */}
      <div className={`${styles.root}${isSubpage ? ` ${styles.sub}` : ""}`}>
        <div ref={layoutRef} className={`${styles.layout}${isWide ? ` ${styles.layoutWide}` : ""}${!isNarrow && navCollapsed ? ` ${styles.layoutCollapsed}` : ""}`}>
          {(isNarrow || !navCollapsed) && (
            <nav ref={navRef} className={styles.nav} aria-label="设置分类">
              {!isNarrow && (
                <div className={styles.navHead}>
                  <button type="button" className={styles.navToggle} onClick={() => setCollapsed(true)} title="收起分类" aria-label="收起分类">
                    <PanelLeftClose size={14} aria-hidden="true" />
                    <span>收起分类</span>
                  </button>
                </div>
              )}
              {groups.map((g) =>
                g.pages.length === 0 ? null : (
                  <section key={g.key} className={styles.group} aria-label={g.label}>
                    <h2 className={styles.groupLabel}>{g.label}</h2>
                    <div className={styles.list}>
                      {g.pages.map((p) => {
                        const off = p.key === "devices" && devices.disabled;
                        const isActive = p.key === activeKey;
                        const value = isNarrow ? valueOf(p.key) : undefined;
                        const Icon = p.icon;
                        return (
                          <button
                            key={p.key} type="button" className={styles.row}
                            aria-current={isActive ? "page" : undefined} aria-disabled={off || undefined}
                            title={off ? devices.reason : p.hint} disabled={off}
                            onClick={() => navigate("settings", p.key)}
                          >
                            <Icon className={styles.icon} strokeWidth={1.75} aria-hidden="true" />
                            <span className={styles.label}>{p.label}</span>
                            {value && <span className={styles.value}>{value}</span>}
                            <ChevronRight className={styles.chev} aria-hidden="true" />
                          </button>
                        );
                      })}
                    </div>
                  </section>
                ),
              )}
              {!isNarrow && (
                <div className={styles.navResize} role="separator" aria-orientation="vertical" title="拖动调整分类栏宽度，双击还原" onPointerDown={onNavResizeDown} onDoubleClick={() => saveNavWidth(null)} />
              )}
            </nav>
          )}
          <div className={styles.content}>
            {!isNarrow && (
              <div className={styles.contentHead}>
                {navCollapsed && (
                  <button type="button" className={styles.navExpand} onClick={() => setCollapsed(false)} title="展开分类" aria-label="展开分类">
                    <PanelLeftOpen size={14} aria-hidden="true" />
                    <span>展开分类</span>
                  </button>
                )}
                <h1 className={styles.title} title={current.hint}>{current.label}</h1>
              </div>
            )}
            <SettingsBody page={current.key} rest={rest} hostName={isMultiHost ? activeHost?.name : undefined} />
          </div>
        </div>
      </div>
    </>
  );
}

function SettingsBody({ page, rest, hostName }: { page: string; rest: string[]; hostName?: string }) {
  switch (page) {
    case "services": return <ServicesPage />;
    case "network": return <NetworkPage />;
    case "connection": return <ConnectionPage />;
    case "devices": return <DevicesPage />;
    case "about": return <AboutPage />;
    case "usage": return <QuotaSection hostName={hostName} />;
    case "git": return <GitView path={rest[0]} />;
    case "notes": return <NotesPage />;
    case "hub": return <HubPage />;
    default: return <AppearancePage />;
  }
}

function AppearancePage() {
  const theme = useTheme();
  return (
    <section className="settings-section">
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
