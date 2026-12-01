import { PanelLeftClose, PanelLeftOpen, Plus } from "lucide-react";
import { hostShortBadge } from "../../lib/hosts";
import { isMac } from "../../lib/shortcuts";
import { useHosts } from "../../lib/useHosts";
import { OsIcon } from "../../osIcon";
import { usePlatform } from "../../platform";
import { IconButton } from "../../ui/IconButton";
import { BrandMark } from "../../ui/Marks";
import { Tooltip } from "../../ui/Tooltip";
import { openAddHostModal, setHostRailCollapsed, useHostRailCollapsed } from "./hostStore";
import { hostRailTooltip, hostStatusTone, shouldShowRailExpandTrigger } from "./model";
import styles from "./HostRail.module.css";

export type HostRailExpandButtonProps = {
  /** Allow rendering in titlebar contexts when the conversation list column is also hidden. */
  forceShow?: boolean;
};

/** Compact 1-click trigger shown whenever the desktop HostRail is collapsed in a multi-host setup. */
export function HostRailExpandButton({ forceShow = false }: HostRailExpandButtonProps = {}) {
  const { isMultiHost } = useHosts();
  const { layout } = usePlatform();
  const railCollapsed = useHostRailCollapsed();

  if (!shouldShowRailExpandTrigger({ narrow: layout === "narrow", isMultiHost, railCollapsed, forceShow })) {
    return null;
  }

  return (
    <Tooltip text="展开主机栏">
      <IconButton label="展开主机栏" onClick={() => setHostRailCollapsed(false)}>
        <PanelLeftOpen size={16} strokeWidth={1.75} />
      </IconButton>
    </Tooltip>
  );
}

/** Far-left 54px collapsible desktop host dock rail; hidden for single-host setups. */
export function HostRail() {
  const { hosts, activeHostId, switchHost } = useHosts();
  const collapsed = useHostRailCollapsed();

  if (hosts.length <= 1 || collapsed) return null;

  return (
    <nav className={styles.rail} aria-label="主机栏">
      <div className={styles.brandTile} aria-hidden="true">
        <BrandMark size={18} />
      </div>
      <div className={styles.divider} aria-hidden="true" />
      <div className={styles.tiles}>
        {hosts.map((host, index) => {
          const active = host.id === activeHostId;
          const tone = hostStatusTone(host);
          const tip = hostRailTooltip(host, index, isMac);
          const badge = hostShortBadge(host.name);
          const os = host.os ?? (host.kind === "local" ? "macos" : "other");
          return (
            <div key={host.id} className={styles.tileRow}>
              {active && <span className={styles.indicator} aria-hidden="true" />}
              <Tooltip text={tip}>
                <button
                  type="button"
                  className={`${styles.tile} ${active ? styles.tileActive : ""}`}
                  onClick={() => void switchHost(host.id)}
                  aria-label={tip}
                  aria-current={active ? "page" : undefined}
                >
                  <OsIcon os={os} size={14} />
                  <span className={styles.badge}>{badge}</span>
                  <span className={`${styles.dot} ${styles[`dot_${tone}`]}`} aria-hidden="true" />
                  {host.waitingCount > 0 && (
                    <span className={styles.waitBadge} aria-hidden="true">
                      {host.waitingCount > 99 ? "99+" : host.waitingCount}
                    </span>
                  )}
                </button>
              </Tooltip>
            </div>
          );
        })}
        <div className={styles.tileRow}>
          <Tooltip text="配对新主机">
            <button
              type="button"
              className={styles.addTile}
              onClick={openAddHostModal}
              title="配对新主机"
              aria-label="配对新主机"
            >
              <Plus size={16} strokeWidth={1.75} />
            </button>
          </Tooltip>
        </div>
      </div>
      <div className={styles.footer}>
        <Tooltip text="收起主机栏">
          <button
            type="button"
            className={styles.collapseBtn}
            onClick={() => setHostRailCollapsed(true)}
            title="收起主机栏"
            aria-label="收起主机栏"
          >
            <PanelLeftClose size={16} strokeWidth={1.75} />
          </button>
        </Tooltip>
      </div>
    </nav>
  );
}
