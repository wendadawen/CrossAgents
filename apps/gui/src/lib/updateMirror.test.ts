import assert from "node:assert/strict";
import { test } from "node:test";
import {
  BUILTIN_UPDATE_MIRRORS,
  applyMirrorPrefix,
  buildMirrorCandidates,
  normalizeMirrorPrefix,
} from "./updateMirror.ts";

test("normalizeMirrorPrefix enforces https and normalizes trailing slash", () => {
  assert.equal(normalizeMirrorPrefix("https://gh-proxy.org"), "https://gh-proxy.org/");
  assert.equal(normalizeMirrorPrefix("https://mirror.example.com/proxy///"), "https://mirror.example.com/proxy/");
  assert.equal(normalizeMirrorPrefix("http://insecure.example.com/"), null);
  assert.equal(normalizeMirrorPrefix("https://user:pass@mirror.example.com/"), null);
  assert.equal(normalizeMirrorPrefix("https://user@mirror.example.com/"), null);
  assert.equal(normalizeMirrorPrefix("https://@mirror.example.com/"), null);
  assert.equal(normalizeMirrorPrefix("https://mirror.example.com/?token=1"), null);
  assert.equal(normalizeMirrorPrefix("https://mirror.example.com/?"), null);
  assert.equal(normalizeMirrorPrefix("https://mirror.example.com/#frag"), null);
  assert.equal(normalizeMirrorPrefix("https://mirror.example.com/#"), null);
  assert.equal(normalizeMirrorPrefix("not-a-url"), null);
  assert.equal(normalizeMirrorPrefix("   "), null);
});

test("applyMirrorPrefix prefixes only GitHub hosts", () => {
  const gh = "https://github.com/wendadawen/CrossAgents/releases/latest/download/latest.json";
  assert.equal(
    applyMirrorPrefix(gh, "https://gh-proxy.org"),
    `https://gh-proxy.org/${gh}`,
  );
  assert.equal(
    applyMirrorPrefix("https://example.com/file.apk", "https://gh-proxy.org/"),
    "https://example.com/file.apk",
  );
});

test("buildMirrorCandidates follows mode priority with GitHub fallback", () => {
  const url = "https://github.com/wendadawen/CrossAgents/releases/latest/download/android-latest.json";
  assert.deepEqual(buildMirrorCandidates(url, { mode: "direct", customUrl: "https://custom.example/" }), [url]);

  const auto = buildMirrorCandidates(url, { mode: "auto", customUrl: "" });
  assert.equal(BUILTIN_UPDATE_MIRRORS[0], "https://ghfast.top/");
  assert.equal(auto.length, BUILTIN_UPDATE_MIRRORS.length + 1);
  assert.equal(auto[0], `${BUILTIN_UPDATE_MIRRORS[0]}${url}`);
  assert.equal(auto[auto.length - 1], url);

  const custom = buildMirrorCandidates(url, { mode: "custom", customUrl: "https://my-mirror.example" });
  assert.equal(custom[0], `https://my-mirror.example/${url}`);
  assert.equal(custom[custom.length - 1], url);
});
