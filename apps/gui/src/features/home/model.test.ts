import assert from "node:assert/strict";
import { test } from "node:test";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { Agent } from "@bindings/Agent";
import {
  asLead,
  buildCreateRunPayload,
  buildStartChatPayload,
  buildWorkspaceList,
  CHATS_SCOPE,
  firstUsableChoice,
  homeMissingNote,
  isUsableChoice,
  leadingModel,
  machineKeyOfAgent,
  matchSlashModel,
  resolveHomeReady,
  resolveWorkspaceContext,
  type OfferedPlugin,
  type WorkspaceSummary,
} from "./model.ts";

const iso = "2026-12-01T00:00:00Z";

function agent(id: string, extra: Partial<Agent> = {}): Agent {
  return {
    id,
    name: id,
    plugin: "claude",
    model: null,
    home: `/code/${id}`,
    cwd: `/code/${id}`,
    config: {},
    status: "idle",
    topic: null,
    archived_at: null,
    node: null,
    created_at: iso,
    ...extra,
  } as Agent;
}

function account(id: string, provider: string, extra: Partial<AccountQuota> = {}): AccountQuota {
  return {
    account: { id, provider, label: id, email: `${id}@example.com`, home: "/tmp", created_at: iso, updated_at: iso } as unknown as AccountQuota["account"],
    status: { logged_in: true } as AccountQuota["status"],
    models: [],
    agents: [],
    ...extra,
  };
}

test("asLead validates model leads and rejects legacy or malformed entries", () => {
  assert.deepEqual(asLead({ plugin: "claude", model: "claude-sonnet-4" }), {
    plugin: "claude",
    model: "claude-sonnet-4",
  });
  assert.deepEqual(asLead({ plugin: "codex", model: "gpt-5", account: "acc-1" }), {
    plugin: "codex",
    model: "gpt-5",
    account: "acc-1",
  });
  assert.equal(asLead(null), undefined);
  assert.equal(asLead({ agentId: "a1" }), undefined);
  assert.equal(asLead({ plugin: "claude", model: 123 }), undefined);
});

test("buildWorkspaceList scopes projects to centre or remote machine and excludes chats", () => {
  const all: WorkspaceSummary[] = [
    { key: CHATS_SCOPE, path: "", name: "Chats", runs: [{ id: "r0" }], agents: [] },
    { key: "/code/alpha", path: "/code/alpha", name: "alpha", runs: [{ id: "r1" }], agents: [] },
    { key: "/code/remote-only", path: "/code/remote-only", name: "remote-only", runs: [], agents: [{ node: "node-1" }] },
  ];
  const localAgents = [
    agent("chat1", { home: "/Users/me/.crossagents/chats/chat1", cwd: "/Users/me/.crossagents/chats/chat1" }),
    agent("beta", { home: "/code/beta", cwd: "/code/beta" }),
  ];
  const remoteAgents = [
    agent("rchat", { node: "node-1", home: "/srv/.crossagents/chats/rchat", cwd: "/srv/.crossagents/chats/rchat" }),
    agent("gamma", { node: "node-1", home: "/srv/gamma", cwd: "/srv/gamma" }),
  ];

  assert.deepEqual(
    buildWorkspaceList({ all, machineAgents: localAgents, isRemoteNode: false }).map((w) => w.key),
    ["/code/alpha", "/code/beta"],
  );
  assert.deepEqual(
    buildWorkspaceList({ all, machineAgents: remoteAgents, isRemoteNode: true }).map((w) => w.key),
    ["/srv/gamma"],
  );
  assert.equal(machineKeyOfAgent({ node: null }), "centre");
  assert.equal(machineKeyOfAgent({ node: "local" }), "centre");
  assert.equal(machineKeyOfAgent({ node: "node-1" }), "node-1");
});

test("resolveWorkspaceContext resolves selected workspace, manual folder override, and path fallback", () => {
  const list = [{ key: "/code/alpha", path: "/code/alpha", name: "alpha" }];
  assert.deepEqual(resolveWorkspaceContext({ list, scope: "/code/alpha" }), {
    current: list[0],
    fallbackScopePath: "/code/alpha",
    cwd: "/code/alpha",
    wsLabel: "alpha",
  });
  assert.deepEqual(resolveWorkspaceContext({ list, scope: "/code/alpha", folder: "/tmp/custom" }), {
    current: list[0],
    fallbackScopePath: "/code/alpha",
    cwd: "/tmp/custom",
    wsLabel: "custom",
  });
  assert.deepEqual(resolveWorkspaceContext({ list, scope: CHATS_SCOPE }), {
    current: undefined,
    fallbackScopePath: undefined,
    cwd: undefined,
    wsLabel: undefined,
  });
});

test("isUsableChoice and firstUsableChoice filter logged-out, at-risk, and egress-blocked accounts", () => {
  const offered: OfferedPlugin[] = [
    { name: "claude", models: ["claude-sonnet-4", "claude-opus-4"], models_pinned: false },
    { name: "codex", models: ["gpt-5-codex"], models_pinned: true },
  ];
  const accounts: AccountQuota[] = [
    account("a-risk", "claude", { at_risk: "rate limit" }),
    account("a-block", "claude", { egress_block: "country changed" }),
    account("b-ok", "codex", { status: { logged_in: true } as AccountQuota["status"] }),
  ];

  assert.equal(isUsableChoice({ plugin: "claude", model: "claude-sonnet-4", account: "a-risk" }, offered, accounts), false);
  assert.equal(isUsableChoice({ plugin: "claude", model: "claude-sonnet-4" }, offered, accounts), false);
  assert.equal(isUsableChoice({ plugin: "codex", model: "gpt-5-codex" }, offered, accounts), true);
  assert.deepEqual(firstUsableChoice(offered, accounts), { plugin: "codex", model: "gpt-5-codex" });
});

test("leadingModel and matchSlashModel resolve exact, variant-base, and slash queries", () => {
  const offered: OfferedPlugin[] = [
    { name: "claude", models: ["claude-sonnet-4"] },
    { name: "cursor", models: ["claude-4-5-sonnet-thinking", "gpt-5-fast"] },
  ];
  const chatModel = { plugin: "cursor", model: "gpt-5-fast", account: "cur-1" };

  assert.deepEqual(leadingModel("@claude-4-5-sonnet 你好", offered, chatModel), {
    choice: { plugin: "cursor", model: "claude-4-5-sonnet-thinking", account: "cur-1" },
    rest: "你好",
  });
  assert.deepEqual(leadingModel("@claude-sonnet-4 fix bug", offered, chatModel), {
    choice: { plugin: "claude", model: "claude-sonnet-4" },
    rest: "fix bug",
  });
  assert.deepEqual(matchSlashModel("/model", offered, chatModel), { kind: "open" });
  assert.deepEqual(matchSlashModel("/model sonnet", offered, chatModel), {
    kind: "pick",
    choice: { plugin: "claude", model: "claude-sonnet-4" },
  });
  assert.deepEqual(matchSlashModel("/model nonexistent", offered, chatModel), {
    kind: "not_found",
    query: "nonexistent",
  });
});

test("payload builders, homeMissingNote, and resolveHomeReady match Home behaviour", () => {
  const chatPayload = buildStartChatPayload({
    choice: { plugin: "claude", model: "claude-sonnet-4" },
    text: "hello",
    cwd: "/code/alpha",
    effort: "high",
    speed: undefined,
    chatPermission: "bypass",
    isRemoteNode: false,
    chatWorktree: true,
  });
  assert.equal(chatPayload.worktree, true);
  assert.equal(chatPayload.node, undefined);

  const remotePayload = buildStartChatPayload({
    choice: { plugin: "claude", model: "claude-sonnet-4" },
    text: "hello",
    cwd: "/srv/alpha",
    chatPermission: null,
    isRemoteNode: true,
    chatWorktree: true,
    activeRemoteId: "node-9",
  });
  assert.equal(remotePayload.worktree, undefined);
  assert.equal(remotePayload.node, "node-9");

  const runPayload = buildCreateRunPayload({
    request: "  ship it  ",
    plannerId: "p1",
    teamIds: ["w1", "w2"],
    attachments: [],
    preset: "semi",
  });
  assert.equal(runPayload.request, "ship it");
  assert.equal(runPayload.worker, "w1");
  assert.deepEqual(runPayload.team, ["w1", "w2"]);

  assert.equal(
    homeMissingNote({
      agentsLoaded: true,
      pluginsLoaded: true,
      isRemoteNode: true,
      activeRemote: { name: "MacMini", online: false },
      offeredLength: 1,
      noModelsText: "none",
    }),
    "节点「MacMini」已离线，请在目标机器重新连接中心",
  );
  assert.equal(resolveHomeReady({ busy: false, request: "hi", mode: "chat", chatModel: { plugin: "claude", model: "m" } }), true);
  assert.equal(resolveHomeReady({ busy: false, request: "hi", mode: "run", lead: { plugin: "claude", model: "m" }, where: undefined }), false);
});
