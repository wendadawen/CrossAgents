package dev.crossagents.android

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.core.content.FileProvider
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.security.MessageDigest
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.atomic.AtomicBoolean

data class AndroidUpdateManifest(
    val version: String,
    val url: String,
    val sha256: String,
    val size: Long,
)

private class HttpStatusException(val status: Int, message: String) : IOException(message)

/**
 * Native APK update checker, downloader, SHA-256 verifier and installer launcher.
 * Exposed to JS as `window.CrossAgentsAndroidUpdater`.
 */
class ApkUpdater(
    private val activity: Activity,
    private val webView: WebView,
) {
    companion object {
        private const val DEFAULT_REPO = "__GITHUB_REPOSITORY__"
        private const val PREFS_NAME = "crossagents_android_prefs"
        private const val KEY_MIRROR_MODE = "update_mirror_mode"
        private const val KEY_MIRROR_CUSTOM = "update_mirror_custom"
        private const val CONNECT_TIMEOUT_MS = 12_000
        private const val READ_TIMEOUT_MS = 30_000
        private const val MANIFEST_CONNECT_TIMEOUT_MS = 10_000
        private const val MANIFEST_READ_TIMEOUT_MS = 15_000
        private const val MAX_REDIRECTS = 8
        private val BUILTIN_MIRRORS = listOf(
            "https://ghfast.top/",
            "https://gh-proxy.org/",
        )
        private val ALLOWED_HOSTS = setOf(
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
            "uploads.github.com",
            "api.github.com",
        )
        private val CDN_REDIRECT_HOSTS = setOf(
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
            "uploads.github.com",
        )
        private val SHA256_RE = Regex("^[0-9a-fA-F]{64}$")
    }

    private data class MirrorConfig(val mode: String, val customUrl: String)

    private val executor = Executors.newSingleThreadExecutor()
    private val executorLock = Any()
    private val checking = AtomicBoolean(false)
    private val downloading = AtomicBoolean(false)

    @Volatile
    private var destroyed = false

    @Volatile
    private var pendingManifest: AndroidUpdateManifest? = null

    @Volatile
    private var lastWorkingMirrorPrefix: String? = null

    @Volatile
    private var downloadedApk: File? = null

    @Volatile
    private var downloadedVersion: String? = null

    @Volatile
    private var pendingInstallAfterPermission: Boolean = false

    @Volatile
    private var lastPermissionNeeded: Boolean = false

    @Volatile
    private var currentStateJson: String = JSONObject()
        .put("state", "idle")
        .put("current", currentVersionName())
        .toString()

    init {
        synchronized(executorLock) {
            if (!destroyed && !executor.isShutdown) {
                try {
                    executor.execute {
                        try {
                            cleanupStaleApks(currentVersionName())
                        } catch (_: Exception) {
                            // ignore best-effort cache sweep on startup
                        }
                    }
                } catch (_: RejectedExecutionException) {
                    // ignore if torn down immediately after construction
                }
            }
        }
    }

    private fun isRepoConfigured(): Boolean {
        val repo = DEFAULT_REPO.trim()
        return repo.isNotEmpty() && !repo.contains("__") && repo.contains("/")
    }

    @JavascriptInterface
    fun getStateJson(): String = currentStateJson

    @JavascriptInterface
    fun getMirrorConfigJson(): String = mirrorConfigJson(loadMirrorConfig()).toString()

    @JavascriptInterface
    fun setMirrorConfig(mode: String?, customUrl: String?): String {
        val rawMode = mode?.trim() ?: "auto"
        val cleanMode = if (rawMode == "auto" || rawMode == "direct" || rawMode == "custom") rawMode else "auto"
        val rawCustom = customUrl?.trim() ?: ""
        val cleanCustom = if (rawCustom.isEmpty()) {
            ""
        } else {
            normalizeMirrorPrefix(rawCustom)
                ?: return JSONObject().put("error", "自定义镜像必须是有效的 https:// 网址").toString()
        }
        if (cleanMode == "custom" && cleanCustom.isEmpty()) {
            return JSONObject().put("error", "选择自定义镜像时，请填写 https:// 镜像地址").toString()
        }
        val cfg = MirrorConfig(cleanMode, cleanCustom)
        saveMirrorConfig(cfg)
        lastWorkingMirrorPrefix = null
        return mirrorConfigJson(cfg).toString()
    }

    @JavascriptInterface
    fun check() {
        val current = currentVersionName()
        if (!isRepoConfigured()) {
            emitState(
                JSONObject()
                    .put("state", "manual")
                    .put("current", current)
                    .put("reason", "当前安装包未配置自动更新源"),
            )
            return
        }
        submitTask(checking, downloading) {
            try {
                emitState(
                    JSONObject()
                        .put("state", "checking")
                        .put("current", current),
                )
                val manifest = loadManifest()
                val cmp = compareSemver(manifest.version, current)
                if (cmp <= 0) {
                    pendingManifest = null
                    downloadedApk = null
                    downloadedVersion = null
                    cleanupStaleApks(current)
                    emitState(
                        JSONObject()
                            .put("state", "latest")
                            .put("current", current)
                            .put("checked_at", nowIso()),
                    )
                    return@submitTask
                }

                pendingManifest = manifest
                val cached = findVerifiedCachedApk(manifest)
                if (cached != null) {
                    downloadedApk = cached
                    downloadedVersion = manifest.version
                    val permNeeded = !canInstallPackages()
                    lastPermissionNeeded = permNeeded
                    emitState(
                        JSONObject()
                            .put("state", "ready")
                            .put("current", current)
                            .put("version", manifest.version)
                            .put("permission_needed", permNeeded),
                    )
                    return@submitTask
                }

                val avail = JSONObject()
                    .put("state", "available")
                    .put("current", current)
                    .put("version", manifest.version)
                    .put("checked_at", nowIso())
                if (manifest.size > 0) {
                    avail.put("size", manifest.size)
                }
                emitState(avail)
            } catch (err: Exception) {
                emitState(
                    JSONObject()
                        .put("state", "error")
                        .put("current", current)
                        .put("message", friendlyError(err))
                        .put("checked_at", nowIso()),
                )
            } finally {
                checking.set(false)
            }
        }
    }

    @JavascriptInterface
    fun download() {
        val current = currentVersionName()
        if (!isRepoConfigured()) {
            emitState(
                JSONObject()
                    .put("state", "manual")
                    .put("current", current)
                    .put("reason", "当前安装包未配置自动更新源"),
            )
            return
        }
        submitTask(
            downloading,
            checking,
            beforeSubmit = {
                pendingManifest?.version?.takeIf { it.isNotEmpty() }?.let { ver ->
                    emitProgress(current, ver, 0)
                }
            },
        ) {
            var tempFile: File? = null
            try {
                val manifest = pendingManifest ?: loadManifest().also { pendingManifest = it }
                if (compareSemver(manifest.version, current) <= 0) {
                    emitState(
                        JSONObject()
                            .put("state", "latest")
                            .put("current", current)
                            .put("checked_at", nowIso()),
                    )
                    return@submitTask
                }

                val already = findVerifiedCachedApk(manifest)
                if (already != null) {
                    downloadedApk = already
                    downloadedVersion = manifest.version
                    activity.runOnUiThread { launchInstallerOrAskPermission() }
                    return@submitTask
                }

                val dir = updatesDir()
                val safeVer = sanitizeVersion(manifest.version)
                val partFile = File(dir, "CrossAgents-Android-$safeVer.apk.part")
                val targetFile = File(dir, "CrossAgents-Android-$safeVer.apk")
                tempFile = partFile

                val prefixes = orderedMirrorPrefixes(lastWorkingMirrorPrefix)
                var lastDownloadErr: Exception? = null
                var downloadedOk = false

                for (prefix in prefixes) {
                    if (partFile.exists()) partFile.delete()
                    emitProgress(current, manifest.version, 0)
                    val candidateUrl = applyMirrorPrefix(manifest.url, prefix)
                    try {
                        val conn = openTrustedHttps(
                            candidateUrl,
                            accept = "application/vnd.android.package-archive, application/octet-stream, */*",
                            readTimeoutMs = 60_000,
                            mirrorPrefix = prefix,
                        )
                        try {
                            val code = conn.responseCode
                            if (code !in 200..299) {
                                throw HttpStatusException(code, "下载失败（HTTP $code）")
                            }
                            val headerLen = conn.getHeaderField("Content-Length")?.toLongOrNull() ?: -1L
                            val totalBytes = if (headerLen > 0) headerLen else manifest.size
                            val digest = MessageDigest.getInstance("SHA-256")
                            val buf = ByteArray(32 * 1024)
                            var readTotal = 0L
                            var lastPercent = 0
                            var lastEmitMs = System.currentTimeMillis()

                            BufferedInputStream(conn.inputStream).use { input ->
                                FileOutputStream(partFile).use { output ->
                                    while (true) {
                                        val n = input.read(buf)
                                        if (n <= 0) break
                                        output.write(buf, 0, n)
                                        digest.update(buf, 0, n)
                                        readTotal += n
                                        if (totalBytes > 0) {
                                            val pct = ((readTotal * 100L) / totalBytes).toInt().coerceIn(1, 99)
                                            val now = System.currentTimeMillis()
                                            if (pct > lastPercent && (now - lastEmitMs >= 120L || pct >= 99)) {
                                                lastPercent = pct
                                                lastEmitMs = now
                                                emitProgress(current, manifest.version, pct)
                                            }
                                        }
                                    }
                                    output.flush()
                                }
                            }

                            if (manifest.size > 0 && readTotal != manifest.size) {
                                partFile.delete()
                                throw IOException("安装包大小不匹配（期望 ${manifest.size} 字节，实际 $readTotal 字节），请重试")
                            }

                            val actualHex = digest.digest().joinToString("") { "%02x".format(it) }
                            if (!actualHex.equals(manifest.sha256, ignoreCase = true)) {
                                partFile.delete()
                                throw IOException("安装包校验失败（SHA-256 不匹配），请重试")
                            }

                            emitProgress(current, manifest.version, 100)
                            lastWorkingMirrorPrefix = prefix
                            downloadedOk = true
                            break
                        } finally {
                            conn.disconnect()
                        }
                    } catch (err: Exception) {
                        partFile.delete()
                        lastDownloadErr = err
                    }
                }

                if (!downloadedOk) {
                    throw lastDownloadErr ?: IOException("下载安装包失败，请稍后重试")
                }

                // Clean older APKs before promoting the newly verified file.
                dir.listFiles()?.forEach { child ->
                    if (child.absolutePath != partFile.absolutePath &&
                        (child.name.endsWith(".apk") || child.name.endsWith(".part"))
                    ) {
                        child.delete()
                    }
                }
                if (targetFile.exists()) targetFile.delete()
                if (!partFile.renameTo(targetFile)) {
                    partFile.copyTo(targetFile, overwrite = true)
                    partFile.delete()
                }

                downloadedApk = targetFile
                downloadedVersion = manifest.version
                activity.runOnUiThread { launchInstallerOrAskPermission() }
            } catch (err: Exception) {
                tempFile?.delete()
                emitState(
                    JSONObject()
                        .put("state", "error")
                        .put("current", current)
                        .put("message", friendlyError(err))
                        .put("checked_at", nowIso()),
                )
            } finally {
                downloading.set(false)
            }
        }
    }

    @JavascriptInterface
    fun install() {
        val cached = downloadedApk
        if (cached != null && cached.exists()) {
            activity.runOnUiThread { launchInstallerOrAskPermission() }
            return
        }
        download()
    }

    @JavascriptInterface
    fun openInstallPermissionSettings() {
        activity.runOnUiThread { openUnknownSourcesSettings() }
    }

    fun onHostResume() {
        val apk = downloadedApk
        if (apk == null || !apk.exists()) {
            pendingInstallAfterPermission = false
            return
        }
        if (pendingInstallAfterPermission) {
            pendingInstallAfterPermission = false
            if (canInstallPackages()) {
                launchInstallerOrAskPermission()
            }
            return
        }
        if (lastPermissionNeeded && canInstallPackages()) {
            lastPermissionNeeded = false
            val ver = downloadedVersion ?: pendingManifest?.version ?: return
            emitState(
                JSONObject()
                    .put("state", "ready")
                    .put("current", currentVersionName())
                    .put("version", ver)
                    .put("permission_needed", false),
            )
        }
    }

    private fun submitTask(
        busyFlag: AtomicBoolean,
        otherFlag: AtomicBoolean,
        beforeSubmit: () -> Unit = {},
        task: () -> Unit,
    ): Boolean {
        synchronized(executorLock) {
            if (destroyed || executor.isShutdown || otherFlag.get() || !busyFlag.compareAndSet(false, true)) {
                return false
            }
            beforeSubmit()
            return try {
                executor.execute { task() }
                true
            } catch (_: RejectedExecutionException) {
                busyFlag.set(false)
                false
            }
        }
    }

    fun destroy() {
        synchronized(executorLock) {
            destroyed = true
            executor.shutdownNow()
        }
    }

    private fun launchInstallerOrAskPermission() {
        val apk = downloadedApk ?: return
        val ver = downloadedVersion ?: pendingManifest?.version ?: return
        val current = currentVersionName()
        if (!apk.exists()) {
            emitState(
                JSONObject()
                    .put("state", "error")
                    .put("current", current)
                    .put("message", "下载的安装包已失效，请重新下载")
                    .put("checked_at", nowIso()),
            )
            return
        }

        if (!canInstallPackages()) {
            lastPermissionNeeded = true
            pendingInstallAfterPermission = true
            emitState(
                JSONObject()
                    .put("state", "ready")
                    .put("current", current)
                    .put("version", ver)
                    .put("permission_needed", true),
            )
            openUnknownSourcesSettings()
            return
        }

        lastPermissionNeeded = false
        pendingInstallAfterPermission = false
        emitState(
            JSONObject()
                .put("state", "ready")
                .put("current", current)
                .put("version", ver)
                .put("permission_needed", false),
        )

        try {
            val authority = "${activity.packageName}.apkupdate.fileprovider"
            val uri = FileProvider.getUriForFile(activity, authority, apk)
            val intent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, "application/vnd.android.package-archive")
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            activity.startActivity(intent)
        } catch (err: Exception) {
            emitState(
                JSONObject()
                    .put("state", "error")
                    .put("current", current)
                    .put("message", "无法调起系统安装器：${err.message ?: "未知错误"}")
                    .put("checked_at", nowIso()),
            )
        }
    }

    private fun openUnknownSourcesSettings() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        try {
            val intent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${activity.packageName}"),
            )
            activity.startActivity(intent)
        } catch (_: Exception) {
            try {
                val fallback = Intent(
                    Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.parse("package:${activity.packageName}"),
                )
                activity.startActivity(fallback)
            } catch (_: Exception) {
                // ignore if no settings handler exists
            }
        }
    }

    private fun canInstallPackages(): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            activity.packageManager.canRequestPackageInstalls()
        } else {
            true
        }
    }

    private fun normalizeMirrorPrefix(raw: String?): String? {
        val trimmed = raw?.trim() ?: ""
        if (trimmed.isEmpty()) return null
        return try {
            val uri = URI(trimmed)
            val scheme = uri.scheme?.lowercase(Locale.US) ?: ""
            val host = uri.host?.lowercase(Locale.US) ?: ""
            if (scheme != "https" || host.isEmpty() || uri.userInfo != null) return null
            if (uri.rawQuery != null || uri.rawFragment != null) return null
            val portPart = if (uri.port != -1 && uri.port != 443) ":${uri.port}" else ""
            val rawPath = (uri.rawPath ?: "").trimEnd('/')
            "$scheme://$host$portPart$rawPath/"
        } catch (_: Exception) {
            null
        }
    }

    private fun loadMirrorConfig(): MirrorConfig {
        val prefs = activity.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val rawMode = prefs.getString(KEY_MIRROR_MODE, "auto")?.trim() ?: "auto"
        val mode = if (rawMode == "auto" || rawMode == "direct" || rawMode == "custom") rawMode else "auto"
        val customUrl = normalizeMirrorPrefix(prefs.getString(KEY_MIRROR_CUSTOM, "")) ?: ""
        return MirrorConfig(mode = mode, customUrl = customUrl)
    }

    private fun saveMirrorConfig(cfg: MirrorConfig) {
        val prefs = activity.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit()
            .putString(KEY_MIRROR_MODE, cfg.mode)
            .putString(KEY_MIRROR_CUSTOM, cfg.customUrl)
            .apply()
    }

    private fun mirrorConfigJson(cfg: MirrorConfig): JSONObject {
        val arr = JSONArray()
        BUILTIN_MIRRORS.forEach { arr.put(it) }
        return JSONObject()
            .put("mode", cfg.mode)
            .put("customUrl", cfg.customUrl)
            .put("builtinMirrors", arr)
    }

    private fun orderedMirrorPrefixes(preferred: String? = null): List<String?> {
        val cfg = loadMirrorConfig()
        val out = ArrayList<String?>(6)
        fun addUnique(prefix: String?) {
            if (!out.contains(prefix)) out.add(prefix)
        }
        if (cfg.mode == "direct") {
            addUnique(null)
            return out
        }
        if (preferred != null) addUnique(preferred)
        if (cfg.mode == "custom") {
            normalizeMirrorPrefix(cfg.customUrl)?.let { addUnique(it) }
        }
        BUILTIN_MIRRORS.forEach { addUnique(it) }
        addUnique(null)
        return out
    }

    private fun applyMirrorPrefix(targetUrl: String, prefix: String?): String {
        val cleanPrefix = normalizeMirrorPrefix(prefix) ?: return targetUrl
        val host = try {
            URI(targetUrl).host?.lowercase(Locale.US) ?: ""
        } catch (_: Exception) {
            return targetUrl
        }
        if (host !in ALLOWED_HOSTS) return targetUrl
        return "$cleanPrefix$targetUrl"
    }

    private fun loadManifest(): AndroidUpdateManifest {
        val primaryUrl = "https://github.com/$DEFAULT_REPO/releases/latest/download/android-latest.json"
        var lastErr: Exception? = null
        for (prefix in orderedMirrorPrefixes()) {
            val candidateUrl = applyMirrorPrefix(primaryUrl, prefix)
            try {
                val body = fetchString(
                    candidateUrl,
                    accept = "application/json",
                    mirrorPrefix = prefix,
                    connectTimeoutMs = MANIFEST_CONNECT_TIMEOUT_MS,
                    readTimeoutMs = MANIFEST_READ_TIMEOUT_MS,
                )
                val manifest = parseManifestJson(body)
                lastWorkingMirrorPrefix = prefix
                return manifest
            } catch (err: Exception) {
                lastErr = err
            }
        }
        return try {
            loadManifestFromReleasesApi()
        } catch (_: Exception) {
            throw lastErr ?: IOException("无法获取有效的更新清单")
        }
    }

    private fun loadManifestFromReleasesApi(): AndroidUpdateManifest {
        val apiUrl = "https://api.github.com/repos/$DEFAULT_REPO/releases?per_page=8"
        val body = fetchString(
            apiUrl,
            accept = "application/vnd.github+json",
            allowApiHost = true,
        )
        val releases = JSONArray(body)
        for (i in 0 until releases.length()) {
            val rel = releases.optJSONObject(i) ?: continue
            if (rel.optBoolean("draft", false) || rel.optBoolean("prerelease", false)) continue
            val assets = rel.optJSONArray("assets") ?: continue

            var manifestUrl: String? = null
            for (j in 0 until assets.length()) {
                val asset = assets.optJSONObject(j) ?: continue
                val name = optStr(asset, "name")
                val dl = optStr(asset, "browser_download_url")
                if (name == "android-latest.json" && dl.isNotEmpty()) {
                    manifestUrl = dl
                    break
                }
            }

            if (manifestUrl != null) {
                return parseManifestJson(fetchString(manifestUrl, accept = "application/json"))
            }
        }
        throw IOException("未找到可用的 Android 更新清单")
    }

    private fun parseManifestJson(raw: String): AndroidUpdateManifest {
        val obj = JSONObject(raw)
        val version = optStr(obj, "version").ifEmpty {
            optStr(obj, "tag").removePrefix("v").removePrefix("V")
        }
        val url = optStr(obj, "url")
        val sha256 = optStr(obj, "sha256")
        val size = obj.optLong("size", 0L)
        if (version.isEmpty() || url.isEmpty()) {
            throw IOException("更新清单格式无效")
        }
        if (!SHA256_RE.matches(sha256)) {
            throw IOException("更新清单缺少有效的 SHA-256 校验值")
        }
        validateTrustedHttpsUrl(url)
        return AndroidUpdateManifest(version = version, url = url, sha256 = sha256, size = size)
    }

    private fun fetchString(
        urlStr: String,
        accept: String,
        mirrorPrefix: String? = null,
        allowApiHost: Boolean = false,
        connectTimeoutMs: Int = CONNECT_TIMEOUT_MS,
        readTimeoutMs: Int = READ_TIMEOUT_MS,
    ): String {
        val conn = openTrustedHttps(
            urlStr,
            accept = accept,
            readTimeoutMs = readTimeoutMs,
            mirrorPrefix = mirrorPrefix,
            allowApiHost = allowApiHost,
            connectTimeoutMs = connectTimeoutMs,
        )
        return try {
            val code = conn.responseCode
            if (code !in 200..299) {
                throw HttpStatusException(code, "请求失败（HTTP $code）")
            }
            conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
        } finally {
            conn.disconnect()
        }
    }

    private fun openTrustedHttps(
        urlStr: String,
        accept: String,
        readTimeoutMs: Int,
        mirrorPrefix: String? = null,
        allowApiHost: Boolean = false,
        connectTimeoutMs: Int = CONNECT_TIMEOUT_MS,
    ): HttpURLConnection {
        var currentUrl = urlStr
        for (hop in 0..MAX_REDIRECTS) {
            validateTrustedHttpsUrl(
                currentUrl,
                mirrorPrefix = mirrorPrefix,
                allowCdnRedirect = hop > 0,
                allowApiHost = allowApiHost,
            )
            val conn = (URL(currentUrl).openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = false
                connectTimeout = connectTimeoutMs
                readTimeout = readTimeoutMs
                setRequestProperty("User-Agent", "CrossAgents-Android/${currentVersionName()}")
                setRequestProperty("Accept", accept)
            }
            val code = conn.responseCode
            if (code == 301 || code == 302 || code == 303 || code == 307 || code == 308) {
                val loc = conn.getHeaderField("Location")
                conn.disconnect()
                if (loc.isNullOrBlank()) {
                    throw IOException("下载重定向缺少目标地址")
                }
                currentUrl = URL(URL(currentUrl), loc).toString()
                continue
            }
            return conn
        }
        throw IOException("更新重定向次数过多")
    }

    private fun validateTrustedHttpsUrl(
        urlStr: String,
        mirrorPrefix: String? = null,
        allowCdnRedirect: Boolean = false,
        allowApiHost: Boolean = false,
    ) {
        if (!isRepoConfigured()) {
            throw IOException("当前安装包未配置自动更新源")
        }
        val cleanPrefix = normalizeMirrorPrefix(mirrorPrefix)
        if (cleanPrefix != null && urlStr.startsWith(cleanPrefix)) {
            val innerUrl = urlStr.removePrefix(cleanPrefix)
            validateTrustedHttpsUrl(
                innerUrl,
                mirrorPrefix = null,
                allowCdnRedirect = allowCdnRedirect,
                allowApiHost = false,
            )
            return
        }
        val uri = URI(urlStr)
        val scheme = uri.scheme?.lowercase(Locale.US) ?: ""
        val host = uri.host?.lowercase(Locale.US) ?: ""
        if (scheme != "https" || host.isEmpty() || uri.userInfo != null) {
            throw IOException("拒绝从不受信任的地址获取更新：$host")
        }
        if (uri.port != -1 && uri.port != 443) {
            throw IOException("拒绝使用非标准端口获取更新：${uri.port}")
        }
        val rawPath = uri.rawPath ?: ""
        if (
            rawPath.contains('\\') ||
            rawPath.contains("%2f", ignoreCase = true) ||
            rawPath.split('/').any { it == "." || it == ".." || it.contains("%2e", ignoreCase = true) }
        ) {
            throw IOException("拒绝包含非法路径的更新地址")
        }
        val path = uri.path ?: ""
        val repoPrefix = "/${DEFAULT_REPO.trim('/')}"
        if (host == "github.com") {
            val matchesRepo = path.length > repoPrefix.length &&
                path.substring(0, repoPrefix.length).equals(repoPrefix, ignoreCase = true)
            val rest = if (matchesRepo) path.substring(repoPrefix.length) else ""
            val validReleasePath = rest.startsWith("/releases/download/") ||
                rest == "/releases/latest/download/android-latest.json"
            if (!validReleasePath) {
                throw IOException("拒绝从不受信任的 GitHub 仓库路径获取更新：$path")
            }
            return
        }
        if (host == "api.github.com" && allowApiHost) {
            val apiPrefix = "/repos$repoPrefix"
            val matchesRepo = path.length > apiPrefix.length &&
                path.substring(0, apiPrefix.length).equals(apiPrefix, ignoreCase = true)
            val rest = if (matchesRepo) path.substring(apiPrefix.length) else ""
            if (rest == "/releases" || rest.startsWith("/releases/")) {
                return
            }
            throw IOException("拒绝从不受信任的 GitHub API 路径获取更新：$path")
        }
        if (allowCdnRedirect && host in CDN_REDIRECT_HOSTS) {
            return
        }
        throw IOException("拒绝从不受信任的地址获取更新：$host")
    }

    private fun findVerifiedCachedApk(manifest: AndroidUpdateManifest): File? {
        if (!SHA256_RE.matches(manifest.sha256)) return null
        val file = File(updatesDir(), "CrossAgents-Android-${sanitizeVersion(manifest.version)}.apk")
        if (!file.exists() || !file.isFile) return null
        if (manifest.size > 0 && file.length() != manifest.size) {
            file.delete()
            return null
        }
        val hex = computeFileSha256(file)
        if (hex.equals(manifest.sha256, ignoreCase = true)) return file
        file.delete()
        return null
    }

    private fun computeFileSha256(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        val buf = ByteArray(32 * 1024)
        FileInputStream(file).use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                digest.update(buf, 0, n)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    private fun updatesDir(): File {
        val dir = File(activity.cacheDir, "updates")
        if (!dir.exists()) dir.mkdirs()
        return dir
    }

    private fun cleanupStaleApks(current: String) {
        if (downloading.get() || current.isBlank() || current == "0.0.0") return
        val dir = File(activity.cacheDir, "updates")
        if (!dir.exists() || !dir.isDirectory) return
        dir.listFiles()?.forEach { child ->
            if (!child.isFile) return@forEach
            val name = child.name
            if (name.endsWith(".part")) {
                if (!downloading.get()) child.delete()
                return@forEach
            }
            if (name.startsWith("CrossAgents-Android-") && name.endsWith(".apk")) {
                val ver = name.removePrefix("CrossAgents-Android-").removeSuffix(".apk")
                if (ver.isNotEmpty() && compareSemver(ver, current) <= 0) {
                    child.delete()
                }
            }
        }
        if (downloadedApk?.exists() == false) {
            downloadedApk = null
            downloadedVersion = null
        }
    }

    private fun sanitizeVersion(ver: String): String =
        ver.replace(Regex("[^0-9A-Za-z._-]"), "_")

    private fun emitProgress(current: String, version: String, percent: Int) {
        emitState(
            JSONObject()
                .put("state", "downloading")
                .put("current", current)
                .put("version", version)
                .put("percent", percent),
        )
    }

    private fun emitState(obj: JSONObject) {
        val json = obj.toString()
        currentStateJson = json
        if (destroyed) return
        val js = "window.__crossagentsAndroidUpdateState&&window.__crossagentsAndroidUpdateState(${JSONObject.quote(json)})"
        activity.runOnUiThread {
            if (destroyed || activity.isFinishing || activity.isDestroyed) return@runOnUiThread
            try {
                webView.evaluateJavascript(js, null)
            } catch (_: Exception) {
                // WebView might be torn down during shutdown
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun currentVersionName(): String {
        return try {
            activity.packageManager.getPackageInfo(activity.packageName, 0).versionName ?: "0.0.0"
        } catch (_: Exception) {
            "0.0.0"
        }
    }

    private fun optStr(obj: JSONObject, key: String): String =
        if (obj.isNull(key)) "" else obj.optString(key, "").trim()

    private fun nowIso(): String {
        val fmt = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", Locale.US)
        fmt.timeZone = TimeZone.getTimeZone("UTC")
        return fmt.format(Date())
    }

    private data class ParsedSemver(val core: IntArray, val pre: List<String>)

    private fun parseSemver(raw: String): ParsedSemver {
        val clean = raw.trim().removePrefix("v").removePrefix("V").substringBefore('+')
        val dashIdx = clean.indexOf('-')
        val coreStr = if (dashIdx >= 0) clean.substring(0, dashIdx) else clean
        val preStr = if (dashIdx >= 0) clean.substring(dashIdx + 1) else ""
        val parts = coreStr.split('.')
        val core = intArrayOf(
            parts.getOrNull(0)?.toIntOrNull() ?: 0,
            parts.getOrNull(1)?.toIntOrNull() ?: 0,
            parts.getOrNull(2)?.toIntOrNull() ?: 0,
        )
        val pre = if (preStr.isEmpty()) emptyList() else preStr.split('.').filter { it.isNotEmpty() }
        return ParsedSemver(core, pre)
    }

    private fun compareSemver(remote: String, current: String): Int {
        val r = parseSemver(remote)
        val c = parseSemver(current)
        for (i in 0 until 3) {
            if (r.core[i] != c.core[i]) return r.core[i].compareTo(c.core[i])
        }
        if (r.pre.isEmpty() && c.pre.isEmpty()) return 0
        if (r.pre.isEmpty()) return 1
        if (c.pre.isEmpty()) return -1
        val maxLen = maxOf(r.pre.size, c.pre.size)
        for (i in 0 until maxLen) {
            val ri = r.pre.getOrNull(i) ?: return -1
            val ci = c.pre.getOrNull(i) ?: return 1
            if (ri == ci) continue
            val rn = ri.toLongOrNull()
            val cn = ci.toLongOrNull()
            return when {
                rn != null && cn != null -> rn.compareTo(cn)
                rn != null -> -1
                cn != null -> 1
                else -> ri.compareTo(ci)
            }
        }
        return 0
    }

    private fun friendlyError(err: Exception): String {
        return when (err) {
            is HttpStatusException -> when (err.status) {
                403, 429 -> "GitHub 接口限流，请稍后再试"
                else -> err.message ?: "网络请求失败（HTTP ${err.status}）"
            }
            else -> err.message?.takeIf { it.isNotBlank() } ?: "无法连接更新服务器"
        }
    }
}
