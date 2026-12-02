// 设置 → Hub: the remote control for the local hub. Remote mode has no hub of ours to control:
// it only says where the window is connected.
import { useCallback, useMemo, useState } from "react";
import { useAgents } from "../../components";
import type { HubLogs } from "../../bridge";
import { restartHub, startHub, stopHub, useHubControl } from "../../lib/hubControl";
import { useConnectionState } from "../../lib/useConnection";
import { Banner } from "../../ui/Banner";
import { HubPanel } from "./HubPanel";
import { toHubView } from "./hubModel";

export function HubPage() {
  const connection = useConnectionState();
  const hub = useHubControl();
  const agents = useAgents().data;
  const [logs, setLogs] = useState<{ open: boolean; data?: HubLogs; error?: string; loading?: boolean }>({ open: false });
  const view = useMemo(() => (hub.status ? toHubView(hub.status, agents) : undefined), [hub.status, agents]);

  const loadLogs = useCallback(() => {
    const control = window.crossagents?.hub;
    if (!control) return;
    setLogs((l) => ({ ...l, loading: true }));
    control.logs(200).then(
      (data) => setLogs((l) => ({ ...l, data, error: undefined, loading: false })),
      (err) => setLogs((l) => ({ ...l, data: undefined, error: err instanceof Error ? err.message : String(err), loading: false })),
    );
  }, []);

  const activeHost = connection?.hosts.find((h) => h.id === connection.activeHostId);
  if (activeHost?.kind === "remote") {
    return <Banner>连着 {activeHost.name || activeHost.rawHost || "另一台电脑"} 上的 Hub，这里不能启停它</Banner>;
  }
  if (!hub.local) return <Banner>只有桌面版能管理本机的 Hub</Banner>;
  if (!view) return hub.error ? <Banner tone="error">{hub.error}</Banner> : null;
  return (
    <HubPanel
      view={view}
      busy={hub.busy}
      error={hub.error}
      onStart={startHub}
      onStop={stopHub}
      onRestart={restartHub}
      logs={{ open: logs.open, lines: logs.data?.lines, error: logs.error, loading: logs.loading }}
      onToggleLogs={() => {
        const open = !logs.open;
        setLogs((l) => ({ ...l, open }));
        if (open) loadLogs();
      }}
      onRefreshLogs={loadLogs}
    />
  );
}
