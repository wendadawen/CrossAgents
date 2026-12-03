import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { applyAndroidPatches, patchMainActivityKt, patchManifestXml } from "./patch-android-manifest.mjs";

const SAMPLE_MANIFEST = `<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <application
        android:icon="@mipmap/ic_launcher"
        android:label="@string/app_name">
        <activity android:name=".MainActivity" android:exported="true" />
    </application>
</manifest>
`;

const SAMPLE_ACTIVITY_BRACEFUL = `package dev.crossagents.android

import android.os.Bundle
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
  }
}
`;

const SAMPLE_ACTIVITY_BRACELESS = `package dev.crossagents.android

class MainActivity : TauriActivity()
`;

test("patchManifestXml injects permissions, FileProvider, KeepAliveService idempotently", () => {
  const once = patchManifestXml(SAMPLE_MANIFEST);
  for (const needle of [
    "android.permission.INTERNET",
    "android.permission.CAMERA",
    "android.permission.REQUEST_INSTALL_PACKAGES",
    "android.permission.FOREGROUND_SERVICE",
    "android.permission.FOREGROUND_SERVICE_REMOTE_MESSAGING",
    "android.permission.POST_NOTIFICATIONS",
    "android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS",
    'android:name=".ApkUpdateFileProvider"',
    'android:authorities="${applicationId}.apkupdate.fileprovider"',
    'android:resource="@xml/apk_update_paths"',
    'android:name=".KeepAliveService"',
    'android:foregroundServiceType="remoteMessaging"',
    'android:windowSoftInputMode="adjustResize"',
  ]) {
    assert.ok(once.includes(needle), `expected manifest to include ${needle}`);
  }
  assert.ok(!once.includes("usesCleartextTraffic"), "expected manifest not to enable cleartext traffic");
  assert.equal(patchManifestXml(once), once);
});

test("patchManifestXml makes the keyboard resize MainActivity, replacing a pan", () => {
  const panned = SAMPLE_MANIFEST.replace('android:exported="true"', 'android:exported="true" android:windowSoftInputMode="adjustPan|stateHidden"');
  const out = patchManifestXml(panned);
  assert.ok(out.includes('android:windowSoftInputMode="adjustResize"'));
  assert.ok(!out.includes("adjustPan"));
  assert.equal(out.match(/windowSoftInputMode/g).length, 1);
});

test("patchMainActivityKt supports braceful and braceless MainActivity idempotently", () => {
  const braceful = patchMainActivityKt(SAMPLE_ACTIVITY_BRACEFUL);
  assert.ok(braceful.includes("import android.webkit.WebView"));
  assert.ok(braceful.includes("import androidx.activity.OnBackPressedCallback"));
  assert.ok(braceful.includes('addJavascriptInterface(updater, "CrossAgentsAndroidUpdater")'));
  assert.ok(braceful.includes('addJavascriptInterface(KeepAliveBridge(this), "CrossAgentsAndroidKeepAlive")'));
  assert.ok(braceful.includes("window.__crossagentsHandleBack"));
  assert.ok(braceful.includes("KeepAliveService.refreshNotification(this)"));
  assert.ok(braceful.includes("override fun onResume()"));
  assert.ok(braceful.includes("override fun onDestroy()"));
  assert.ok(braceful.includes("crossAgentsUpdater?.destroy()"));
  assert.ok(braceful.includes("enableEdgeToEdge()"));
  assert.ok(braceful.includes("fitPageToVisibleArea()"));
  assert.ok(braceful.includes("WindowInsetsCompat.Type.ime()"));
  assert.ok(braceful.includes("import androidx.core.view.ViewCompat"));
  assert.equal(patchMainActivityKt(braceful), braceful);

  const braceless = patchMainActivityKt(SAMPLE_ACTIVITY_BRACELESS);
  assert.ok(braceless.includes("class MainActivity : TauriActivity() {"));
  assert.ok(braceless.includes("override fun onWebViewCreate(webView: WebView)"));
  assert.equal(patchMainActivityKt(braceless), braceless);
});

test("patchMainActivityKt ignores braces inside strings, templates, char literals and comments", () => {
  const tricky = `package dev.crossagents.android

class MainActivity : TauriActivity() {
  // a stray } in a line comment {
  /* block } comment { /* nested } */ still } comment */
  private val open = '{'
  private val quote = '\\''
  private val close = "}"
  private val template = "value: \${listOf(1).map { it + 1 }} }"
  private val escaped = "say \\"}\\" {"
  private val raw = """
    } { \${"}"}
  """
}
trailing }
`;
  const patched = patchMainActivityKt(tricky);
  const bridgeAt = patched.indexOf("override fun onResume()");
  const classEnd = patched.indexOf("\n}\ntrailing }");
  assert.ok(bridgeAt > patched.indexOf('private val raw'), "bridges land after the last member");
  assert.ok(classEnd > bridgeAt, "bridges land inside the class body");
  assert.equal(patchMainActivityKt(patched), patched);
});

test("patchMainActivityKt rejects an unterminated class body", () => {
  assert.throws(
    () => patchMainActivityKt("package a\n\nclass MainActivity : TauriActivity() {\n  val s = \"}\"\n"),
    /unmatched/,
  );
});

test("applyAndroidPatches populates kotlin sources, xml paths, and substitutes repository", () => {
  const tmpRoot = mkdtempSync(path.join(os.tmpdir(), "crossagents-android-patch-"));
  try {
    const mainDir = path.join(tmpRoot, "app", "src", "main");
    const pkgDir = path.join(mainDir, "java", "dev", "crossagents", "android");
    mkdirSync(pkgDir, { recursive: true });
    writeFileSync(path.join(mainDir, "AndroidManifest.xml"), SAMPLE_MANIFEST);
    writeFileSync(path.join(pkgDir, "MainActivity.kt"), SAMPLE_ACTIVITY_BRACEFUL);

    applyAndroidPatches(tmpRoot, { repo: "wendadawen/CrossAgents" });

    assert.ok(existsSync(path.join(mainDir, "res", "xml", "apk_update_paths.xml")));
    assert.ok(existsSync(path.join(mainDir, "res", "drawable", "ic_stat_crossagents.xml")));
    for (const file of [
      "ApkUpdateFileProvider.kt",
      "ApkUpdater.kt",
      "KeepAliveService.kt",
      "KeepAliveBridge.kt",
      "MediaSavePlugin.kt",
    ]) {
      assert.ok(existsSync(path.join(pkgDir, file)), `missing ${file}`);
    }

    const updaterKt = readFileSync(path.join(pkgDir, "ApkUpdater.kt"), "utf8");
    assert.ok(updaterKt.includes('private const val DEFAULT_REPO = "wendadawen/CrossAgents"'));
    assert.ok(!updaterKt.includes("__GITHUB_REPOSITORY__"));

    const manifest = readFileSync(path.join(mainDir, "AndroidManifest.xml"), "utf8");
    assert.ok(manifest.includes('android:name=".KeepAliveService"'));
  } finally {
    rmSync(tmpRoot, { recursive: true, force: true });
  }
});
