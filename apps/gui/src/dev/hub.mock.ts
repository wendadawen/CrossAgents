// 设置 → Hub and its banners: the local hub running, with a newer one shipped, stopped by the
// person, and older than the window. No real paths, tokens or addresses.
import type { HubStatus } from "../bridge";
import { emptyState, type MockState } from "./MockBridge";
import { team } from "./fixtures";

const LOG = [
  "2026-11-30T09:12:03Z  INFO hub: listening on 127.0.0.1:7878",
  "2026-11-30T09:12:04Z  INFO plugins: claude 2.1.0, codex 0.9.2",
  "2026-11-30T09:14:31Z  INFO agent ada: started (claude)",
  "2026-11-30T09:15:02Z  INFO run oauth-login: planning",
  "2026-11-30T09:20:47Z  WARN agent rex: reply took 38s",
  "2026-11-30T10:02:19Z  INFO run oauth-login: task api-client passed",
  "2026-11-30T10:41:55Z  INFO notes: team note ui-v5 written by rex",
  "2026-11-30T11:33:08Z  INFO token: Authorization: Bearer ***",
];

export type HubScene = "running" | "update" | "stopped" | "stale";

export function hubScene(kind: HubScene): MockState {
  const { ada, rex, mia, sam } = team();
  const up = (h: number) => ({ started_at: new Date(Date.now() - h * 3600_000).toISOString(), uptime_secs: Math.round(h * 3600) });
  const base: HubStatus = {
    running: true, pid: 4242, running_version: "0.3.72", shipped_version: "0.3.72", ui_version: "0.3.72",
    update_available: false, older_than_ui: false, manually_stopped: false, ...up(3.1),
  };
  const status: HubStatus =
    kind === "update" ? { ...base, running_version: "0.3.71", update_available: true, ...up(26) }
    : kind === "stale" ? { ...base, running_version: "0.3.70", shipped_version: "0.3.70", older_than_ui: true, ...up(50) }
    : kind === "stopped" ? { ...base, running: false, pid: null, running_version: null, started_at: null, uptime_secs: null, manually_stopped: true }
    : base;
  const agents = [{ ...ada, status: "running" as const }, { ...rex, status: "running" as const }, mia, sam];
  return { ...emptyState(), agents, hub: { status, logs: LOG } };
}
