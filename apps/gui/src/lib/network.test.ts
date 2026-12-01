import assert from "node:assert/strict";
import { test } from "node:test";
import type { EgressCandidate } from "../../../../packages/protocol/bindings/EgressCandidate.ts";
import {
  CN_GUARD_CANDIDATE_PROVIDERS,
  formatExitBadge,
  formatProxyChoiceLabel,
  formatProxyOptionLabel,
  isChinaCountry,
  maskProxyUrl,
  proxyName,
  shortProxyAddress,
} from "./network.ts";

test("isChinaCountry detects CN case-insensitively", () => {
  assert.equal(isChinaCountry("CN"), true);
  assert.equal(isChinaCountry("cn"), true);
  assert.equal(isChinaCountry("US"), false);
  assert.equal(isChinaCountry(null), false);
});

test("formatExitBadge is one short line: region and latency, never the IP", () => {
  assert.deepEqual(formatExitBadge(null), { text: "未测", tone: "idle" });
  assert.deepEqual(
    formatExitBadge({ ip: "203.0.113.23", country: "US", via_proxy: true, latency_ms: 150 }),
    { text: "US · 150ms", tone: "ok", routeLabel: "经代理" },
  );
  assert.deepEqual(
    formatExitBadge({ ip: "198.51.100.2", country: "CN", via_proxy: false, latency_ms: 28 }),
    { text: "CN 国内 · 28ms", tone: "cn", routeLabel: "无代理" },
  );
  assert.deepEqual(
    formatExitBadge({ via_proxy: true, error: "timeout" }),
    { text: "检测失败", tone: "warn" },
  );
  for (const exit of [
    { ip: "203.0.113.23", country: "HK", via_proxy: true, latency_ms: 361 },
    { ip: "198.51.100.2", country: "CN", via_proxy: false },
  ]) {
    assert.equal(formatExitBadge(exit).text.includes(exit.ip), false);
  }
});

test("proxyName and the picker line never carry an address, a host or a user name", () => {
  const named: EgressCandidate = {
    value: "http://user-vendor:secret@proxy.example.test:18080",
    label: "美区节点 (user-vendor:***@proxy.example.test:18080)",
    source: "custom",
    ip: "203.0.113.9",
    country: "us",
    latency_ms: 361,
  };
  const bare: EgressCandidate = { value: "http://user-vendor:secret@proxy.example.test:18080", label: "user-vendor:***@proxy.example.test:18080", source: "custom" };
  const system: EgressCandidate = { value: "http://10.0.0.2:3128", label: "系统代理 (10.0.0.2:3128)", source: "system" };
  assert.equal(proxyName(named), "美区节点");
  assert.equal(proxyName(bare), "自定义代理");
  assert.equal(proxyName(system), "系统代理");
  assert.equal(proxyName({ value: "http://127.0.0.1:7890", label: "本机 :7890", source: "local" }), "本机 :7890");
  assert.equal(formatProxyOptionLabel(named), "US · 美区节点 · 361ms");
  assert.equal(formatProxyOptionLabel(bare), "自定义代理 · 不通");
  for (const c of [named, bare, system]) {
    const line = formatProxyOptionLabel(c);
    for (const secret of ["user-vendor", "proxy.example.test", "203.0.113.9", "10.0.0.2", "://"]) {
      assert.equal(line.includes(secret), false, `${line} leaks ${secret}`);
    }
  }
});

test("formatProxyChoiceLabel renders plain labels with zero jargon", () => {
  const candidates: EgressCandidate[] = [
    { value: "direct", label: "无代理", source: "direct" },
    { value: "http://127.0.0.1:7890", label: "本机 :7890", source: "local", ip: "43.132.1.1", country: "US" },
  ];
  assert.equal(formatProxyChoiceLabel(null, candidates), "跟随默认");
  assert.equal(formatProxyChoiceLabel("direct", candidates), "无代理");
  assert.equal(formatProxyChoiceLabel("http://127.0.0.1:7890", candidates), "本机 :7890");
  assert.equal(formatProxyChoiceLabel("socks5://127.0.0.1:1080", candidates), "自定义代理");
  assert.ok(CN_GUARD_CANDIDATE_PROVIDERS.includes("antigravity"));
});

test("maskProxyUrl and shortProxyAddress redact embedded passwords while keeping direct/plain URLs", () => {
  assert.equal(maskProxyUrl("direct"), "direct");
  assert.equal(maskProxyUrl("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
  assert.equal(
    maskProxyUrl("http://user-vendor:secret123@sfoproxy.example.test:18080"),
    "http://user-vendor:***@sfoproxy.example.test:18080",
  );
  assert.equal(
    maskProxyUrl("user-vendor:p@ss:123@sfoproxy.example.test:18080"),
    "user-vendor:***@sfoproxy.example.test:18080",
  );
  assert.equal(
    shortProxyAddress("http://user-vendor:secret123@sfoproxy.example.test:18080"),
    "user-vendor:***@sfoproxy.example.test:18080",
  );
});
