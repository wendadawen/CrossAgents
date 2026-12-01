import assert from "node:assert/strict";
import { test } from "node:test";
import type { HostSummary } from "../../hostTypes.ts";
import {
  crossHostWaitLabel,
  hostRailTooltip,
  hostShortcutLabel,
  hostStatusText,
  hostStatusTone,
  onlineHostCount,
  shouldShowRailExpandTrigger,
} from "./model.ts";

const makeHost = (extra: Partial<HostSummary> = {}): HostSummary => ({
  id: "h1",
  kind: "remote",
  name: "Office Mac",
  rawHost: "office-mac.local",
  status: "connected",
  waitingCount: 0,
  runningCount: 0,
  ...extra,
});

test("hostStatusText & hostStatusTone return factual status labels", () => {
  const local = makeHost({ id: "local", kind: "local", name: "My Mac", path: "local" });
  assert.equal(hostStatusTone(local), "ok");
  assert.equal(hostStatusText(local), "本机");
  assert.equal(hostStatusText(local, { includeLocalOnline: true }), "本机 · 在线");

  const p2p = makeHost({ path: "direct", rttMs: 11.4, via: "link" });
  assert.equal(hostStatusTone(p2p), "ok");
  assert.equal(hostStatusText(p2p), "P2P 直连 · 11ms");

  const relay = makeHost({ path: "relay", via: "link" });
  assert.equal(hostStatusTone(relay), "relay");
  assert.equal(hostStatusText(relay), "中继在线");

  const https = makeHost({ path: "direct", via: "direct" });
  assert.equal(hostStatusTone(https), "ok");
  assert.equal(hostStatusText(https), "HTTPS 直连");

  const connecting = makeHost({ status: "connecting" });
  assert.equal(hostStatusTone(connecting), "connecting");
  assert.equal(hostStatusText(connecting), "连接中");

  const offline = makeHost({ status: "offline" });
  assert.equal(hostStatusTone(offline), "offline");
  assert.equal(hostStatusText(offline), "离线");

  const revoked = makeHost({ status: "revoked" });
  assert.equal(hostStatusTone(revoked), "offline");
  assert.equal(hostStatusText(revoked), "授权已吊销");
});

test("shouldShowRailExpandTrigger guarantees a visible expand trigger whenever desktop HostRail collapses", () => {
  assert.equal(
    shouldShowRailExpandTrigger({ narrow: false, isMultiHost: true, railCollapsed: true }),
    true,
  );
  assert.equal(
    shouldShowRailExpandTrigger({ narrow: false, isMultiHost: true, railCollapsed: false }),
    false,
  );
  assert.equal(
    shouldShowRailExpandTrigger({ narrow: false, isMultiHost: false, railCollapsed: true }),
    false,
  );
  assert.equal(
    shouldShowRailExpandTrigger({ narrow: true, isMultiHost: true, railCollapsed: true }),
    false,
  );
  assert.equal(
    shouldShowRailExpandTrigger({ narrow: true, isMultiHost: true, railCollapsed: true, forceShow: true }),
    true,
  );
  assert.equal(
    shouldShowRailExpandTrigger({ narrow: true, isMultiHost: false, railCollapsed: true, forceShow: true }),
    false,
  );
});

test("hostRailTooltip includes full name, status, and platform shortcut", () => {
  const p2p = makeHost({ name: "Mac Studio", path: "direct", rttMs: 11 });
  assert.equal(hostShortcutLabel(0, true), "⌘1");
  assert.equal(hostShortcutLabel(1, false), "Ctrl+2");
  assert.equal(hostShortcutLabel(9, true), "");
  assert.equal(hostRailTooltip(p2p, 1, true), "Mac Studio · P2P 直连 · 11ms · ⌘2");
});

test("crossHostWaitLabel formats single and multi-host waiting summaries", () => {
  assert.equal(crossHostWaitLabel([], 0), null);
  assert.equal(
    crossHostWaitLabel([makeHost({ name: "Linux-GPU", waitingCount: 2 })], 2),
    "Linux-GPU · 2 项等你",
  );
  assert.equal(
    crossHostWaitLabel(
      [makeHost({ id: "a", name: "Linux-GPU", waitingCount: 2 }), makeHost({ id: "b", name: "Office", waitingCount: 1 })],
      3,
    ),
    "Linux-GPU 等 2 台主机 · 3 项等你",
  );
  assert.equal(
    onlineHostCount([makeHost({ id: "a", status: "connected" }), makeHost({ id: "b", status: "offline" })]),
    1,
  );
});
