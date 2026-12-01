import assert from "node:assert/strict";
import test from "node:test";
import type { AccountQuota } from "@bindings/AccountQuota";
import { isAccountUsable, parseModelList, preferredAccount, relayHint } from "./accounts.ts";

test("a relay reads as its host, a loopback one as 本机中转", () => {
  assert.equal(relayHint("https://relay.example.test/v1"), "relay.example.test");
  assert.equal(relayHint("relay.example.test:8443/api"), "relay.example.test");
  assert.equal(relayHint("http://127.0.0.1:3000/v1"), "本机中转");
  assert.equal(relayHint("http://localhost:8080"), "本机中转");
  assert.equal(relayHint("http://[::1]:9000"), "本机中转");
  assert.equal(relayHint("https://user:secret@relay.example.test/v1"), "relay.example.test");
  assert.equal(relayHint(""), undefined);
  assert.equal(relayHint(undefined), undefined);
});

test("可用模型 splits by line, drops blanks and repeats", () => {
  assert.deepEqual(parseModelList("gpt-5\n\n  gpt-5-mini \ngpt-5"), ["gpt-5", "gpt-5-mini"]);
  assert.deepEqual(parseModelList("a, b，c"), ["a", "b", "c"]);
  assert.deepEqual(parseModelList("   "), []);
});

const row = (id: string, logged_in: boolean, at_risk?: string, egress_block?: string) =>
  ({ account: { id }, status: { logged_in }, at_risk, egress_block }) as unknown as AccountQuota;

test("with no login picked, the hub's choice is strictly a usable logged-in account", () => {
  assert.equal(isAccountUsable(row("ok", true)), true);
  assert.equal(isAccountUsable(row("off", false)), false);
  assert.equal(isAccountUsable(row("risk", true, "paused")), false);
  assert.equal(isAccountUsable(row("egress", true, undefined, "confirm")), false);

  assert.equal(preferredAccount([row("a", false), row("b", true, "paused"), row("c", true, undefined, "confirm"), row("d", true)])?.account.id, "d");
  assert.equal(preferredAccount([row("a", true, "paused"), row("b", false)]), undefined);
  assert.equal(preferredAccount([row("a", true, undefined, "confirm")]), undefined);
  assert.equal(preferredAccount([]), undefined);
});
