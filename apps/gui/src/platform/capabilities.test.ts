import assert from "node:assert/strict";
import { test } from "node:test";
import type { CrossAgentsBridge } from "../bridge";
import { capabilitiesOf, isTauriDesktop, NO_CAPABILITIES, windowCommand } from "./capabilities.ts";

const bridge = (extra: Partial<CrossAgentsBridge>): CrossAgentsBridge =>
  ({ request: async () => ({}), startEvents() {}, onEvent: () => () => {}, onStatus: () => () => {}, ...extra }) as unknown as CrossAgentsBridge;

test("no bridge: nothing is possible", () => {
  assert.deepEqual(capabilitiesOf(undefined), NO_CAPABILITIES);
  assert.deepEqual(capabilitiesOf(null), NO_CAPABILITIES);
});

test("a bare bridge has no optional abilities", () => {
  assert.deepEqual(capabilitiesOf(bridge({})), NO_CAPABILITIES);
});

test("abilities follow the optional members", () => {
  const can = capabilitiesOf(
    bridge({
      terminalStart() {},
      onTerminal: () => () => {},
      updates: {} as CrossAgentsBridge["updates"],
      remoteClient: {} as CrossAgentsBridge["remoteClient"],
      notify() {},
    }),
  );
  assert.equal(can.terminal, true);
  assert.equal(can.updates, true);
  assert.equal(can.pairing, true);
  assert.equal(can.notify, true);
  assert.equal(can.browser, false);
  assert.equal(can.connection, false);
  assert.equal(capabilitiesOf(bridge({ terminalStart() {} })).terminal, false);
  assert.equal(capabilitiesOf(bridge({ nativeBrowser: {} as CrossAgentsBridge["nativeBrowser"] })).browser, true);
});

test("isTauriDesktop requires both __TAURI__ and desktop target", () => {
  assert.equal(isTauriDesktop(true, "desktop"), true);
  assert.equal(isTauriDesktop(false, "desktop"), false);
  assert.equal(isTauriDesktop(true, "android"), false);
  assert.equal(isTauriDesktop(true, "web"), false);
});

test("windowCommand forwards to bridge.command when present", () => {
  const sent: string[] = [];
  windowCommand("maximize", bridge({ command: (name) => sent.push(name) }));
  windowCommand("minimize", undefined);
  assert.deepEqual(sent, ["maximize"]);
});
