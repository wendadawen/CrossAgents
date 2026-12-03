import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const BRIDGE_MARKER = "// CROSSAGENTS_ANDROID_BRIDGES";
const DEFAULT_REPO = "wendadawen/CrossAgents";

const REQUIRED_PERMISSIONS = [
  '<uses-permission android:name="android.permission.INTERNET" />',
  '<uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />',
  '<uses-permission android:name="android.permission.CAMERA" />',
  '<uses-feature android:name="android.hardware.camera" android:required="false" />',
  '<uses-permission android:name="android.permission.REQUEST_INSTALL_PACKAGES" />',
  '<uses-permission android:name="android.permission.FOREGROUND_SERVICE" />',
  '<uses-permission android:name="android.permission.FOREGROUND_SERVICE_REMOTE_MESSAGING" />',
  '<uses-permission android:name="android.permission.POST_NOTIFICATIONS" />',
  '<uses-permission android:name="android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS" />',
];

const FILE_PROVIDER_XML = `        <provider
            android:name=".ApkUpdateFileProvider"
            android:authorities="\${applicationId}.apkupdate.fileprovider"
            android:exported="false"
            android:grantUriPermissions="true">
            <meta-data
                android:name="android.support.FILE_PROVIDER_PATHS"
                android:resource="@xml/apk_update_paths" />
        </provider>`;

const KEEP_ALIVE_SERVICE_XML = `        <service
            android:name=".KeepAliveService"
            android:exported="false"
            android:foregroundServiceType="remoteMessaging" />`;

const MAIN_ACTIVITY_BRIDGES = `    ${BRIDGE_MARKER}
    private var crossAgentsUpdater: ApkUpdater? = null

    override fun onWebViewCreate(webView: WebView) {
        val updater = ApkUpdater(this, webView)
        crossAgentsUpdater = updater
        webView.addJavascriptInterface(updater, "CrossAgentsAndroidUpdater")
        webView.addJavascriptInterface(KeepAliveBridge(this), "CrossAgentsAndroidKeepAlive")
        super.onWebViewCreate(webView)
        fitPageToVisibleArea()
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                webView.evaluateJavascript(
                    "(function(){try{return Boolean(window.__crossagentsHandleBack&&window.__crossagentsHandleBack())}catch(e){return false}})()",
                ) { result ->
                    if (result?.trim() != "true") {
                        moveTaskToBack(true)
                    }
                }
            }
        })
    }

    // The template's enableEdgeToEdge() draws the page under the status bar, the navigation bar
    // and the keyboard, and on Android 15 the window no longer shrinks for the keyboard either:
    // the WebView kept its full height and Chromium panned the whole page up to show the input,
    // so the header slid under the status bar.
    // Pad the content view by the bars and by the keyboard instead, so the page is laid out in
    // exactly the area the person can see: the header stays, the conversation gets shorter and
    // the composer sits on the keyboard. Consumed here, so nothing below pads a second time.
    private fun fitPageToVisibleArea() {
        val content = findViewById<ViewGroup>(android.R.id.content) ?: return
        ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
            view.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime.bottom))
            WindowInsetsCompat.CONSUMED
        }
        ViewCompat.requestApplyInsets(content)
    }

    override fun onResume() {
        super.onResume()
        crossAgentsUpdater?.onHostResume()
        KeepAliveService.refreshNotification(this)
    }

    override fun onDestroy() {
        crossAgentsUpdater?.destroy()
        crossAgentsUpdater = null
        super.onDestroy()
    }`;

export function patchManifestXml(rawXml) {
  let xml = rawXml;
  if (!xml.includes("<application")) {
    throw new Error("patch-android-manifest: <application not found in AndroidManifest.xml");
  }
  if (!xml.includes("</application>")) {
    throw new Error("patch-android-manifest: </application> not found in AndroidManifest.xml");
  }

  const additions = REQUIRED_PERMISSIONS.filter((line) => !xml.includes(line));
  if (additions.length > 0) {
    const inserted = additions.map((line) => `    ${line}`).join("\n");
    xml = xml.replace("<application", `${inserted}\n    <application`);
  }

  // The keyboard resizes the window (pre-Android 11 needs this to report the keyboard's insets
  // at all), never pans it: a pan pushes the page's header off the top (MainActivity
  // fitPageToVisibleArea).
  xml = xml.replace(/<activity\b[^>]*android:name="\.MainActivity"[^>]*>/s, (tag) =>
    /android:windowSoftInputMode="[^"]*"/.test(tag)
      ? tag.replace(/android:windowSoftInputMode="[^"]*"/, 'android:windowSoftInputMode="adjustResize"')
      : tag.replace("<activity", '<activity\n            android:windowSoftInputMode="adjustResize"'),
  );

  const appComponents = [];
  if (!xml.includes('android:name=".ApkUpdateFileProvider"')) {
    appComponents.push(FILE_PROVIDER_XML);
  }
  if (!xml.includes('android:name=".KeepAliveService"')) {
    appComponents.push(KEEP_ALIVE_SERVICE_XML);
  }
  if (appComponents.length > 0) {
    xml = xml.replace("</application>", `${appComponents.join("\n")}\n    </application>`);
  }

  return xml;
}

/** Index just past the Kotlin string literal starting at `i` (`"..."` or `"""..."""`), or -1. */
function skipKotlinString(src, i) {
  const raw = src.startsWith('"""', i);
  let j = i + (raw ? 3 : 1);
  while (j < src.length) {
    if (raw ? src.startsWith('"""', j) : src[j] === '"') {
      if (raw) {
        while (src[j + 3] === '"') j++;
        return j + 3;
      }
      return j + 1;
    }
    if (!raw && src[j] === "\\") {
      j += 2;
    } else if (src[j] === "$" && src[j + 1] === "{") {
      const end = findClosingBrace(src, j + 2);
      if (end === -1) return -1;
      j = end + 1;
    } else {
      j++;
    }
  }
  return -1;
}

/**
 * Index of the `}` closing a block whose `{` sits just before `from`, ignoring braces inside
 * string literals (and their `${}` templates), char literals and comments; -1 when unmatched.
 */
function findClosingBrace(src, from) {
  let depth = 1;
  let i = from;
  while (i < src.length) {
    const ch = src[i];
    if (ch === "/" && src[i + 1] === "/") {
      const eol = src.indexOf("\n", i);
      if (eol === -1) return -1;
      i = eol + 1;
    } else if (ch === "/" && src[i + 1] === "*") {
      let nesting = 1;
      i += 2;
      while (i < src.length && nesting > 0) {
        if (src[i] === "/" && src[i + 1] === "*") {
          nesting++;
          i += 2;
        } else if (src[i] === "*" && src[i + 1] === "/") {
          nesting--;
          i += 2;
        } else {
          i++;
        }
      }
      if (nesting > 0) return -1;
    } else if (ch === '"') {
      i = skipKotlinString(src, i);
      if (i === -1) return -1;
    } else if (ch === "'") {
      i += src[i + 1] === "\\" ? 3 : 2;
      while (i < src.length && src[i] !== "'") i++;
      i++;
    } else {
      if (ch === "{") depth++;
      else if (ch === "}" && --depth === 0) return i;
      i++;
    }
  }
  return -1;
}

export function patchMainActivityKt(rawSource) {
  let source = rawSource;
  if (source.includes(BRIDGE_MARKER)) {
    return source;
  }

  for (const importLine of [
    "import android.webkit.WebView",
    "import androidx.activity.OnBackPressedCallback",
    "import android.view.ViewGroup",
    "import androidx.core.view.ViewCompat",
    "import androidx.core.view.WindowInsetsCompat",
  ]) {
    if (!source.includes(importLine)) {
      const pkgMatch = source.match(/^package\s+[^\r\n]+/m);
      if (!pkgMatch) {
        throw new Error("patch-android-manifest: package declaration not found in MainActivity.kt");
      }
      const insertAt = pkgMatch.index + pkgMatch[0].length;
      source = `${source.slice(0, insertAt)}\n${importLine}${source.slice(insertAt)}`;
    }
  }

  const classMatch = source.match(/class\s+MainActivity\s*:\s*TauriActivity\(\s*\)/);
  if (!classMatch) {
    throw new Error("patch-android-manifest: class MainActivity : TauriActivity() not found in MainActivity.kt");
  }

  const afterHeaderIdx = classMatch.index + classMatch[0].length;
  const rest = source.slice(afterHeaderIdx);
  const openRel = rest.search(/\{/);

  if (openRel === -1) {
    return `${source.slice(0, afterHeaderIdx)} {\n${MAIN_ACTIVITY_BRIDGES}\n}\n${rest.replace(/^\s*/, "")}`;
  }

  const openIdx = afterHeaderIdx + openRel;
  const closeIdx = findClosingBrace(source, openIdx + 1);

  if (closeIdx === -1) {
    throw new Error("patch-android-manifest: unmatched '{' in MainActivity.kt");
  }

  const beforeClose = source.slice(0, closeIdx).replace(/[ \t]*$/, "");
  const needsLeadingNewline = beforeClose.endsWith("{") || !beforeClose.endsWith("\n");
  const separator = needsLeadingNewline ? "\n" : "";
  return `${beforeClose}${separator}${MAIN_ACTIVITY_BRIDGES}\n${source.slice(closeIdx)}`;
}

export function applyAndroidPatches(androidGenRoot, opts = {}) {
  const srcDir =
    opts.srcDir ??
    fileURLToPath(new URL("../android-src", import.meta.url));
  const repo = (opts.repo ?? process.env.GITHUB_REPOSITORY ?? DEFAULT_REPO).trim() || DEFAULT_REPO;

  const mainDir = path.join(androidGenRoot, "app", "src", "main");
  const manifestPath = path.join(mainDir, "AndroidManifest.xml");
  if (!existsSync(manifestPath)) {
    throw new Error(`patch-android-manifest: missing ${manifestPath}`);
  }

  const nextXml = patchManifestXml(readFileSync(manifestPath, "utf8"));
  writeFileSync(manifestPath, nextXml);

  const xmlDir = path.join(mainDir, "res", "xml");
  mkdirSync(xmlDir, { recursive: true });
  copyFileSync(
    path.join(srcDir, "apk_update_paths.xml"),
    path.join(xmlDir, "apk_update_paths.xml"),
  );

  const drawableDir = path.join(mainDir, "res", "drawable");
  mkdirSync(drawableDir, { recursive: true });
  copyFileSync(
    path.join(srcDir, "ic_stat_crossagents.xml"),
    path.join(drawableDir, "ic_stat_crossagents.xml"),
  );

  const pkgDir = path.join(mainDir, "java", "dev", "crossagents", "android");
  mkdirSync(pkgDir, { recursive: true });

  for (const name of ["ApkUpdateFileProvider.kt", "KeepAliveService.kt", "KeepAliveBridge.kt", "MediaSavePlugin.kt"]) {
    copyFileSync(path.join(srcDir, name), path.join(pkgDir, name));
  }

  const updaterSrc = readFileSync(path.join(srcDir, "ApkUpdater.kt"), "utf8");
  if (!updaterSrc.includes("__GITHUB_REPOSITORY__")) {
    throw new Error("patch-android-manifest: __GITHUB_REPOSITORY__ placeholder missing in ApkUpdater.kt");
  }
  writeFileSync(
    path.join(pkgDir, "ApkUpdater.kt"),
    updaterSrc.replaceAll("__GITHUB_REPOSITORY__", repo),
  );

  const mainActivityPath = path.join(pkgDir, "MainActivity.kt");
  if (!existsSync(mainActivityPath)) {
    throw new Error(`patch-android-manifest: missing ${mainActivityPath}`);
  }
  const nextActivity = patchMainActivityKt(readFileSync(mainActivityPath, "utf8"));
  writeFileSync(mainActivityPath, nextActivity);

  return { manifestPath, mainActivityPath, pkgDir, xmlDir };
}

const isCli = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isCli) {
  const androidGenRoot = fileURLToPath(new URL("../src-tauri/gen/android", import.meta.url));
  const res = applyAndroidPatches(androidGenRoot);
  console.log("patch-android-manifest: updated", res.manifestPath, "and", res.mainActivityPath);
}
