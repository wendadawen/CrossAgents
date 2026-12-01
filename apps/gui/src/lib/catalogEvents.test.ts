import assert from "node:assert/strict";
import { test } from "node:test";
import { catalogEvent } from "./catalogEvents.ts";

test("account, network, and CLI install lifecycle events update model pickers without spamming output lines", () => {
  for (const type of ["account.created", "account.removed", "account.login_finished"]) {
    assert.equal(catalogEvent(type), "reset", type);
  }
  for (const type of [
    "plugin.changed",
    "account.updated",
    "account.quota_updated",
    "network.changed",
    "cli.install.started",
    "cli.install.finished",
  ]) {
    assert.equal(catalogEvent(type), "refresh", type);
  }
  assert.equal(catalogEvent("cli.install.output"), undefined);
  assert.equal(catalogEvent("agent.message"), undefined);
});
