import assert from "node:assert/strict";
import { test } from "node:test";
import type { EgressCandidate } from "../../../../bindings/EgressCandidate.ts";
import {
  CN_GUARD_CANDIDATE_PROVIDERS,
  formatExitBadge,
  formatProxyChoiceLabel,
  isChinaCountry,
  maskProxyUrl,
  shortProxyAddress,
} from "./network.ts";

test("isChinaCountry detects CN case-insensitively", () => {
  assert.equal(isChinaCountry("CN"), true);
  assert.equal(isChinaCountry("cn"), true);
  assert.equal(isChinaCountry("US"), false);
  assert.equal(isChinaCountry(null), false);
});

test("formatExitBadge highlights verified non-CN vs mainland CN exit IPs", () => {
  assert.deepEqual(formatExitBadge(null), { text: "尚未实测 IP", tone: "idle" });
  assert.deepEqual(
    formatExitBadge({ ip: "43.132.141.23", country: "US", via_proxy: true, latency_ms: 150 }),
    { text: "[US] 43.132.141.23 · 150ms", tone: "ok", routeLabel: "经代理" },
  );
  assert.deepEqual(
    formatExitBadge({ ip: "112.90.1.2", country: "CN", via_proxy: false, latency_ms: 28 }),
    { text: "[CN] 112.90.1.2 · 国内 IP · 28ms", tone: "cn", routeLabel: "直连" },
  );
  assert.deepEqual(
    formatExitBadge({ via_proxy: true, error: "timeout" }),
    { text: "检测失败", tone: "warn" },
  );
});

test("formatProxyChoiceLabel renders plain labels with zero jargon", () => {
  const candidates: EgressCandidate[] = [
    { value: "direct", label: "直连", source: "direct" },
    { value: "http://127.0.0.1:7890", label: "本机 :7890", source: "local", ip: "43.132.1.1", country: "US" },
  ];
  assert.equal(formatProxyChoiceLabel(null, candidates), "跟随默认");
  assert.equal(formatProxyChoiceLabel("direct", candidates), "直连");
  assert.equal(formatProxyChoiceLabel("http://127.0.0.1:7890", candidates), "本机 :7890");
  assert.equal(formatProxyChoiceLabel("socks5://127.0.0.1:1080", candidates), "socks5://127.0.0.1:1080");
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
