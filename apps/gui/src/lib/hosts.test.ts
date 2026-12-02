import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, RemoteClientSnapshot } from "../bridge";
import type { HostSummary } from "../hostTypes";
import { activeHostOfConnection, cleanHostName, deriveMultiHostView, hostCacheIdentity, hostIdOfConnection, HostSnapshotPark, hostShortBadge } from "./hosts.ts";

test("cleanHostName prefers trimmed alias and strips trailing .local/.lan case-insensitively", () => {
  assert.equal(cleanHostName("wendadawens-MacBook-Pro.local"), "wendadawens-MacBook-Pro");
  assert.equal(cleanHostName("office-server.LOCAL"), "office-server");
  assert.equal(cleanHostName("nas-box.lan"), "nas-box");
  assert.equal(cleanHostName("  dev-node.LAN  "), "dev-node");
  assert.equal(cleanHostName("wendadawens-MacBook-Pro.local", "  家里主力机  "), "家里主力机");
  assert.equal(cleanHostName("my-mac.local", "   "), "my-mac");
});

test("hostShortBadge picks Mac suffixes, uppercase acronyms, first 3 latin chars, or first 2 CJK chars", () => {
  assert.equal(hostShortBadge("Alice's MacBook Pro"), "Pro");
  assert.equal(hostShortBadge("wendadawens-MacBook-Pro"), "Pro");
  assert.equal(hostShortBadge("MacBook Air"), "Air");
  assert.equal(hostShortBadge("office-mac-mini"), "Mini");
  assert.equal(hostShortBadge("Mac Studio"), "Stu");
  assert.equal(hostShortBadge("Studio iMac"), "iMac");
  assert.equal(hostShortBadge("Linux GPU"), "GPU");
  assert.equal(hostShortBadge("prod-server"), "Pro");
  assert.equal(hostShortBadge("wendadawen"), "Wen");
  assert.equal(hostShortBadge("公司电脑"), "公司");
  assert.equal(hostShortBadge("家里主力机"), "家里");
  assert.equal(hostShortBadge(""), "?");
});

test("deriveMultiHostView falls back to local host in plain browser and merges live local stats", () => {
  const browserView = deriveMultiHostView({});
  assert.equal(browserView.hosts.length, 1);
  assert.equal(browserView.activeHostId, "local");
  assert.equal(browserView.activeHost?.name, "本机");
  assert.equal(browserView.isMultiHost, false);
  assert.equal(browserView.totalOtherWaiting, 0);

  const namedView = deriveMultiHostView({
    connection: { bundledHub: true, activeHostId: "local", hosts: [], defaultDeviceName: "my-mac.local" },
    localHubName: "Work-MacBook-Pro.local",
    localOs: "darwin",
    localWaiting: 2,
    localRunning: 3,
  });
  assert.equal(namedView.activeHost?.name, "Work-MacBook-Pro");
  assert.equal(namedView.activeHost?.os, "macos");
  assert.equal(namedView.activeHost?.waitingCount, 2);
  assert.equal(namedView.activeHost?.runningCount, 3);
});

test("deriveMultiHostView handles desktop multi-host pools and mobile snapshots cleanly", () => {
  const desktopConn: ConnectionState = {
    bundledHub: true,
    activeHostId: "dev-gpu",
    hosts: [
      {
        id: "local",
        kind: "local",
        name: "my-mac",
        rawHost: "my-mac",
        status: "connected",
        path: "local",
        waitingCount: 0,
        runningCount: 0,
      },
      {
        id: "dev-gpu",
        kind: "remote",
        name: "gpu-box",
        rawHost: "gpu-box.local",
        status: "connected",
        path: "direct",
        via: "link",
        deviceName: "mac",
        deviceId: "dev-gpu",
        pairedAt: "2026-12-01T10:00:00Z",
        waitingCount: 0,
        runningCount: 0,
      },
    ],
    defaultDeviceName: "my-mac",
  };
  assert.equal(activeHostOfConnection(desktopConn)?.id, "dev-gpu");
  const desktopView = deriveMultiHostView({ connection: desktopConn, localHubName: "本地 Mac.local" });
  assert.equal(desktopView.isMultiHost, true);
  assert.equal(desktopView.activeHostId, "dev-gpu");
  assert.equal(desktopView.activeHost?.name, "gpu-box");
  assert.equal(desktopView.hosts[0].id, "local");
  assert.equal(desktopView.hosts[0].name, "本地 Mac");

  const mobileSnap: RemoteClientSnapshot = {
    platform: "android",
    phase: "connected",
    detail: "",
    pairing: {
      mode: "iroh",
      host: "office-mac.local",
      alias: "办公室 Mac",
      deviceId: "dev-office",
      deviceName: "pixel",
      token: "tok",
      pairedAt: "2026-12-01T10:00:00Z",
    },
    linkStatus: {
      kind: "p2p",
      p2pState: "active",
      p2pInfo: { rttMs: 14, localType: "host", remoteType: "host", ipFamily: "IPv4", hubCandidates: [], connectedAt: 1 },
    },
  };
  const mobileView = deriveMultiHostView({ remote: mobileSnap });
  assert.equal(mobileView.hosts.length, 1);
  assert.equal(mobileView.activeHostId, "dev-office");
  assert.equal(mobileView.activeHost?.name, "办公室 Mac");
  assert.equal(mobileView.activeHost?.rttMs, 14);
  assert.equal(mobileView.activeHost?.path, "direct");

  const unpairedMobile: RemoteClientSnapshot = {
    platform: "web",
    phase: "unpaired",
    detail: "尚未配对",
    pairing: null,
  };
  const emptyView = deriveMultiHostView({ remote: unpairedMobile });
  assert.equal(emptyView.hosts.length, 0);
  assert.equal(emptyView.activeHost, undefined);
  assert.equal(emptyView.activeHostId, "");
});

test("deriveMultiHostView normalizes multi-host pool and sorts otherWaitingHosts descending", () => {
  const hosts: HostSummary[] = [
    {
      id: "local",
      kind: "local",
      name: "MacBook-Pro.local",
      rawHost: "MacBook-Pro.local",
      os: "macos",
      status: "connected",
      path: "local",
      waitingCount: 1,
      runningCount: 2,
    },
    {
      id: "h-gpu",
      kind: "remote",
      name: "linux-gpu.lan",
      rawHost: "linux-gpu.lan",
      alias: "训练机",
      os: "linux",
      status: "connected",
      path: "direct",
      waitingCount: 5,
      runningCount: 4,
    },
    {
      id: "h-mini",
      kind: "remote",
      name: "mac-mini.local",
      rawHost: "mac-mini.local",
      os: "macos",
      status: "connected",
      path: "relay",
      waitingCount: 2,
      runningCount: 0,
    },
    {
      id: "h-idle",
      kind: "remote",
      name: "win-box",
      rawHost: "win-box",
      os: "windows",
      status: "offline",
      waitingCount: 0,
      runningCount: 0,
    },
  ];
  const connection: ConnectionState = {
    bundledHub: true,
    activeHostId: "local",
    hosts,
    defaultDeviceName: "MacBook-Pro",
  };

  const view = deriveMultiHostView({ connection });
  assert.equal(view.isMultiHost, true);
  assert.equal(view.activeHostId, "local");
  assert.equal(view.activeHost?.name, "MacBook-Pro");
  assert.deepEqual(
    view.hosts.map((h) => h.name),
    ["MacBook-Pro", "训练机", "mac-mini", "win-box"],
  );
  assert.deepEqual(
    view.otherWaitingHosts.map((h) => [h.id, h.waitingCount]),
    [["h-gpu", 5], ["h-mini", 2]],
  );
  assert.equal(view.totalOtherWaiting, 7);
  assert.equal(hostIdOfConnection(connection), "local");
});

test("HostSnapshotPark isolates and prunes per-host cached entries and hostCacheIdentity ignores mutable labels", () => {
  const park = new HostSnapshotPark();
  park.currentHostId = "host-a";
  park.save("host-a", { resources: new Map([["agents", ["a1"]]]), plugins: ["claude"], seq: 10 });
  park.save("host-b", { resources: new Map([["agents", ["b1"]]]), plugins: ["codex"], seq: 4 });
  park.save("host-forgotten", { resources: new Map([["agents", ["z1"]]]), seq: 1 });

  park.prune(["host-a", "host-b"]);
  assert.ok(park.get("host-a"));
  assert.ok(park.get("host-b"));
  assert.equal(park.get("host-forgotten"), undefined);
  assert.deepEqual(park.get("host-b")?.resources.get("agents"), ["b1"]);

  const connA: ConnectionState = {
    bundledHub: true,
    activeHostId: "host-a",
    hosts: [
      {
        id: "host-a",
        kind: "remote",
        name: "old-name",
        rawHost: "old-name",
        status: "connected",
        via: "link",
        deviceName: "d",
        deviceId: "d1",
        pairedAt: "2026-12-01",
        waitingCount: 0,
        runningCount: 0,
      },
    ],
    defaultDeviceName: "mac",
  };
  const connRenamed: ConnectionState = {
    ...connA,
    hosts: [{ ...connA.hosts[0], name: "new-name", rawHost: "new-name", deviceName: "d-renamed" }],
  };
  assert.equal(hostCacheIdentity(connA), hostCacheIdentity(connRenamed));
  assert.equal(hostCacheIdentity(undefined, { platform: "web", phase: "connected", detail: "", activeHostId: "host-b", pairing: null }), "host-b");
});

test("deriveMultiHostView applies live activeHubName and activeHubOs to the active remote host immediately", () => {
  const hosts: HostSummary[] = [
    {
      id: "local",
      kind: "local",
      name: "LocalMac",
      rawHost: "LocalMac.local",
      os: "macos",
      status: "connected",
      path: "local",
      waitingCount: 0,
      runningCount: 0,
    },
    {
      id: "mac-b",
      kind: "remote",
      name: "OldRemote",
      rawHost: "OldRemote.local",
      status: "connected",
      path: "direct",
      waitingCount: 1,
      runningCount: 0,
    },
  ];
  const view = deriveMultiHostView({
    connection: { bundledHub: true, activeHostId: "mac-b", hosts, defaultDeviceName: "LocalMac" },
    activeHubName: "RenamedRemote.local",
    activeHubOs: "linux",
    localHubName: "LocalMac.local",
  });
  assert.equal(view.activeHost?.id, "mac-b");
  assert.equal(view.activeHost?.name, "RenamedRemote");
  assert.equal(view.activeHost?.rawHost, "RenamedRemote.local");
  assert.equal(view.activeHost?.os, "linux");
  assert.equal(view.hosts[0].name, "LocalMac");
});

test("HostSnapshotPark refuses to park unpaired and deletes/clears removed hosts", () => {
  const park = new HostSnapshotPark();
  park.save("unpaired", { resources: new Map([["agents", ["x"]]]), seq: 1 });
  assert.equal(park.get("unpaired"), undefined);

  park.currentHostId = "mac-a";
  park.save("mac-a", { resources: new Map([["agents", ["a"]]]), seq: 2 });
  park.save("mac-b", { resources: new Map([["agents", ["b"]]]), seq: 3 });
  park.prune(["mac-b"]);
  assert.equal(park.get("mac-a"), undefined);
  assert.ok(park.get("mac-b"));

  park.clear();
  assert.equal(park.get("mac-b"), undefined);
});
