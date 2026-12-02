import assert from "node:assert/strict";
import { test } from "node:test";
import type { ConnectionState, RemoteClientSnapshot } from "../bridge";
import type { HostSummary } from "../state/hostTypes";
import {
  activeHostOfConnection,
  cleanHostName,
  deriveMultiHostView,
  hostCacheIdentity,
  hostIdOfConnection,
  HostSnapshotPark,
  hostShortBadge,
} from "./hosts.ts";

test("cleanHostName strips trailing .local/.lan case-insensitively without alias", () => {
  assert.equal(cleanHostName("wendadawens-MacBook-Pro.local"), "wendadawens-MacBook-Pro");
  assert.equal(cleanHostName("office-server.LOCAL"), "office-server");
  assert.equal(cleanHostName("nas-box.lan"), "nas-box");
  assert.equal(cleanHostName("  dev-node.LAN.  "), "dev-node");
  assert.equal(cleanHostName("家里主力机"), "家里主力机");
  assert.equal(cleanHostName("   "), "");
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

test("deriveMultiHostView has zero local host fallback when unpaired or uninitialized", () => {
  const emptyView = deriveMultiHostView({});
  assert.equal(emptyView.hosts.length, 0);
  assert.equal(emptyView.activeHost, undefined);
  assert.equal(emptyView.activeHostId, "");
  assert.equal(emptyView.isMultiHost, false);
  assert.equal(emptyView.totalOtherWaiting, 0);

  const emptyConn = deriveMultiHostView({
    connection: { activeHostId: "", hosts: [], clientName: "My Mac" },
  });
  assert.equal(emptyConn.hosts.length, 0);
  assert.equal(emptyConn.activeHostId, "");
  assert.equal(hostIdOfConnection({ activeHostId: "", hosts: [], clientName: "My Mac" }), "");
});

test("deriveMultiHostView handles uniform desktop multi-host pools and mobile snapshots cleanly", () => {
  const desktopConn: ConnectionState = {
    activeHostId: "dev-gpu",
    clientName: "My Mac",
    hosts: [
      {
        id: "dev-loopback",
        hubId: "hub-a",
        name: "my-mac",
        rawHost: "my-mac.local",
        status: "connected",
        path: "direct",
        via: "direct",
        deviceName: "My Mac",
        deviceId: "dev-loopback",
        waitingCount: 0,
        runningCount: 0,
      },
      {
        id: "dev-gpu",
        hubId: "hub-b",
        name: "gpu-box",
        rawHost: "gpu-box.local",
        status: "connected",
        path: "direct",
        via: "link",
        deviceName: "My Mac",
        deviceId: "dev-gpu",
        pairedAt: "2026-12-01T10:00:00Z",
        waitingCount: 0,
        runningCount: 0,
      },
    ],
  };
  assert.equal(activeHostOfConnection(desktopConn)?.id, "dev-gpu");
  const desktopView = deriveMultiHostView({ connection: desktopConn });
  assert.equal(desktopView.isMultiHost, true);
  assert.equal(desktopView.activeHostId, "dev-gpu");
  assert.equal(desktopView.activeHost?.name, "gpu-box");
  assert.equal(desktopView.hosts[0].id, "dev-loopback");
  assert.equal(desktopView.hosts[0].name, "my-mac");

  const mobileSnap: RemoteClientSnapshot = {
    platform: "android",
    phase: "connected",
    detail: "",
    pairing: {
      mode: "iroh",
      hubId: "hub-office",
      host: "office-mac.local",
      deviceId: "dev-office",
      deviceName: "pixel",
      token: "tok",
      pairedAt: "2026-12-01T10:00:00Z",
    },
    linkStatus: {
      kind: "p2p",
      p2pState: "active",
    },
  };
  const mobileView = deriveMultiHostView({ remote: mobileSnap });
  assert.equal(mobileView.hosts.length, 1);
  assert.equal(mobileView.activeHostId, "dev-office");
  assert.equal(mobileView.activeHost?.name, "office-mac");
  assert.equal(mobileView.activeHost?.hubId, "hub-office");
  assert.equal(mobileView.activeHost?.path, "direct");

  const unpairedMobile: RemoteClientSnapshot = {
    platform: "web",
    phase: "unpaired",
    detail: "尚未配对",
    pairing: null,
  };
  const unpairedView = deriveMultiHostView({ remote: unpairedMobile });
  assert.equal(unpairedView.hosts.length, 0);
  assert.equal(unpairedView.activeHost, undefined);
  assert.equal(unpairedView.activeHostId, "");
});

test("deriveMultiHostView normalizes multi-host pool and sorts otherWaitingHosts descending", () => {
  const hosts: HostSummary[] = [
    {
      id: "h-mac",
      hubId: "hub-mac",
      name: "MacBook-Pro.local",
      rawHost: "MacBook-Pro.local",
      os: "macos",
      status: "connected",
      path: "direct",
      via: "direct",
      waitingCount: 1,
      runningCount: 2,
    },
    {
      id: "h-gpu",
      hubId: "hub-gpu",
      name: "linux-gpu.lan",
      rawHost: "linux-gpu.lan",
      os: "linux",
      status: "connected",
      path: "direct",
      via: "link",
      waitingCount: 5,
      runningCount: 4,
    },
    {
      id: "h-mini",
      hubId: "hub-mini",
      name: "mac-mini.local",
      rawHost: "mac-mini.local",
      os: "macos",
      status: "connected",
      path: "relay",
      via: "link",
      waitingCount: 2,
      runningCount: 0,
    },
    {
      id: "h-idle",
      hubId: "hub-idle",
      name: "win-box",
      rawHost: "win-box",
      os: "windows",
      status: "offline",
      via: "link",
      waitingCount: 0,
      runningCount: 0,
    },
  ];
  const connection: ConnectionState = {
    activeHostId: "h-mac",
    hosts,
    clientName: "MacBook-Pro",
  };

  const view = deriveMultiHostView({ connection });
  assert.equal(view.isMultiHost, true);
  assert.equal(view.activeHostId, "h-mac");
  assert.equal(view.activeHost?.name, "MacBook-Pro");
  assert.deepEqual(
    view.hosts.map((h) => h.name),
    ["MacBook-Pro", "linux-gpu", "mac-mini", "win-box"],
  );
  assert.deepEqual(
    view.otherWaitingHosts.map((h) => [h.id, h.waitingCount]),
    [["h-gpu", 5], ["h-mini", 2]],
  );
  assert.equal(view.totalOtherWaiting, 7);
  assert.equal(hostIdOfConnection(connection), "h-mac");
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
    activeHostId: "host-a",
    hosts: [
      {
        id: "host-a",
        hubId: "hub-a",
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
    clientName: "mac",
  };
  const connRenamed: ConnectionState = {
    ...connA,
    hosts: [{ ...connA.hosts[0], name: "new-name", rawHost: "new-name", deviceName: "d-renamed" }],
  };
  assert.equal(hostCacheIdentity(connA), hostCacheIdentity(connRenamed));
  assert.equal(hostCacheIdentity(undefined, { platform: "web", phase: "connected", detail: "", activeHostId: "host-b", pairing: null }), "host-b");
  assert.equal(hostCacheIdentity(undefined, undefined), "unpaired");
});

test("deriveMultiHostView applies live activeHubName and activeHubOs to the active host immediately", () => {
  const hosts: HostSummary[] = [
    {
      id: "mac-a",
      hubId: "hub-a",
      name: "LocalMac",
      rawHost: "LocalMac.local",
      os: "macos",
      status: "connected",
      path: "direct",
      via: "direct",
      waitingCount: 0,
      runningCount: 0,
    },
    {
      id: "mac-b",
      hubId: "hub-b",
      name: "OldRemote",
      rawHost: "OldRemote.local",
      status: "connected",
      path: "direct",
      via: "link",
      waitingCount: 1,
      runningCount: 0,
    },
  ];
  const view = deriveMultiHostView({
    connection: { activeHostId: "mac-b", hosts, clientName: "LocalMac" },
    activeHubName: "RenamedRemote.local",
    activeHubOs: "linux",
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
