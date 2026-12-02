// Settings: 4 focused pages (`hosts`, `device`, `services`, `preferences`) with grouped sidebar
// on wide containers and inset list -> detail navigation on narrow containers (< 720px).

import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import {
  Bot,
  Cable,
  ChevronRight,
  MonitorSmartphone,
  PanelLeftClose,
  PanelLeftOpen,
  SlidersHorizontal,
  type LucideIcon,
} from "lucide-react";
import { ConnectionPage, HostGuide } from "../features/connection";
import { usePlugins } from "../hub";
import { useFeatureSupport } from "../lib/features";
import { useHosts } from "../lib/useHosts";
import { usePlatform } from "../platform";
import { navigate, stepBack, useRoute } from "../router";
import { NarrowBackButton } from "../shell/BackButton";
import { DevicesPage } from "./Devices";
import { PreferencesPage } from "./settings/PreferencesPage";
import { ServicesSettingsPage } from "./settings/ServicesSettingsPage";
import styles from "./Settings.module.css";
import "../usage.css";

export type SettingsPageKey = "hosts" | "device" | "services" | "preferences";

type Page = { key: SettingsPageKey; label: string; icon: LucideIcon; hint?: string };

const GROUPS: { key: string; label: string; pages: Page[] }[] = [
  {
    key: "connect",
    label: "主机与设备",
    pages: [
      { key: "hosts", label: "主机与连接", icon: Cable, hint: "管理已配对主机与连接状态。" },
      { key: "device", label: "当前主机与设备", icon: MonitorSmartphone, hint: "管理当前主机名称、共享配对码与已授权客户端。" },
    ],
  },
  {
    key: "core",
    label: "服务与偏好",
    pages: [
      { key: "services", label: "AI 服务与用量", icon: Bot, hint: "按厂商管理 CLI 引擎、账号、模型、用量与代理。" },
      { key: "preferences", label: "偏好与关于", icon: SlidersHorizontal, hint: "外观主题、设置迁移、版本信息与更新。" },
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
  } catch {
    return null;
  }
};

const readNavCollapsed = (): boolean => {
  try {
    return localStorage.getItem(NAV_COLLAPSED_KEY) === "1";
  } catch {
    return false;
  }
};

/** `page` is one of the 4 canonical settings sections (`#/settings/<page>`). */
export function SettingsView({ page }: { page?: string }) {
  const devices = useFeatureSupport("devices");
  const shown = (p: Page) => p.key !== "device" || !devices.known || devices.show;
  const groups = GROUPS.map((g) => ({ ...g, pages: g.pages.filter(shown) }));
  const pages = groups.flatMap((g) => g.pages);
  const current = pages.find((p) => p.key === page) ?? pages[0];
  const isNarrow = usePlatform().layout === "narrow";
  const [navCollapsed, setNavCollapsed] = useState(readNavCollapsed);
  const [navWidth, setNavWidth] = useState<number | null>(readNavWidth);
  const layoutRef = useRef<HTMLDivElement>(null);
  const navRef = useRef<HTMLElement>(null);
  const route = useRoute();
  const isSubpage = Boolean(page);
  const activeKey = isNarrow && !isSubpage ? undefined : current.key;

  const setCollapsed = (next: boolean) => {
    setNavCollapsed(next);
    try {
      localStorage.setItem(NAV_COLLAPSED_KEY, next ? "1" : "0");
    } catch {
      /* ignore */
    }
  };
  const saveNavWidth = (w: number | null) => {
    setNavWidth(w);
    try {
      if (w === null) localStorage.removeItem(NAV_WIDTH_KEY);
      else localStorage.setItem(NAV_WIDTH_KEY, String(Math.round(w)));
    } catch {
      /* ignore */
    }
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
  const serviceCount = (plugins.data ?? []).filter((p) => p.name !== "external" && (p.cli || p.all_models.length > 0)).length;
  const { hosts, activeHost, isMultiHost } = useHosts();
  const valueOf = (key: SettingsPageKey): string | undefined => {
    switch (key) {
      case "hosts":
        return activeHost ? (hosts.length > 1 ? `${activeHost.name} · ${hosts.length} 台` : activeHost.name) : undefined;
      case "services":
        return serviceCount ? `${serviceCount} 个` : undefined;
      case "preferences":
        return __BUILD__.version;
      case "device":
        return undefined;
    }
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
        <div ref={layoutRef} className={`${styles.layout}${!isNarrow && navCollapsed ? ` ${styles.layoutCollapsed}` : ""}`}>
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
                        const off = p.key === "device" && devices.disabled;
                        const isActive = p.key === activeKey;
                        const value = isNarrow ? valueOf(p.key) : undefined;
                        const Icon = p.icon;
                        return (
                          <button
                            key={p.key}
                            type="button"
                            className={styles.row}
                            aria-current={isActive ? "page" : undefined}
                            aria-disabled={off || undefined}
                            title={off ? devices.reason : p.hint}
                            disabled={off}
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
                <div
                  className={styles.navResize}
                  role="separator"
                  aria-orientation="vertical"
                  title="拖动调整分类栏宽度，双击还原"
                  onPointerDown={onNavResizeDown}
                  onDoubleClick={() => saveNavWidth(null)}
                />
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
            <SettingsBody page={current.key} hostName={isMultiHost ? activeHost?.name : undefined} />
          </div>
        </div>
      </div>
    </>
  );
}

function SettingsBody({ page, hostName }: { page: SettingsPageKey; hostName?: string }) {
  switch (page) {
    case "hosts":
      return <ConnectionPage client={window.crossagents?.remoteClient} />;
    case "device":
      return (
        <>
          <DevicesPage />
          <HostGuide />
        </>
      );
    case "services":
      return <ServicesSettingsPage hostName={hostName} />;
    case "preferences":
      return <PreferencesPage />;
  }
}
