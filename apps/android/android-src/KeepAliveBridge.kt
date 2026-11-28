package dev.crossagents.android

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import android.webkit.JavascriptInterface
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat

/**
 * JS bridge controlling KeepAliveService and Android battery optimization exemptions.
 * Exposed as `window.CrossAgentsAndroidKeepAlive`.
 */
class KeepAliveBridge(private val activity: Activity) {
    companion object {
        private const val PREFS_NAME = "crossagents_android_prefs"
        private const val KEY_ASKED_NOTIF = "asked_post_notifications"
        private const val REQ_POST_NOTIF = 41002
    }

    @JavascriptInterface
    fun isSupported(): Boolean = true

    @JavascriptInterface
    fun isRunning(): Boolean = KeepAliveService.isRunning

    @JavascriptInterface
    fun start(title: String?, text: String?): Boolean {
        maybeRequestNotificationPermissionOnce()
        val cleanTitle = title?.trim().takeUnless { it.isNullOrEmpty() } ?: "CrossAgents"
        val cleanText = text?.trim().takeUnless { it.isNullOrEmpty() } ?: "已保持后台连接"
        KeepAliveService.startOrUpdate(activity.applicationContext, cleanTitle, cleanText)
        return KeepAliveService.isRunning
    }

    @JavascriptInterface
    fun update(title: String?, text: String?) {
        if (!KeepAliveService.isRunning) return
        val cleanTitle = title?.trim().takeUnless { it.isNullOrEmpty() } ?: "CrossAgents"
        val cleanText = text?.trim().takeUnless { it.isNullOrEmpty() } ?: "已保持后台连接"
        KeepAliveService.updateNotificationOnly(activity.applicationContext, cleanTitle, cleanText)
    }

    @JavascriptInterface
    fun stop() {
        KeepAliveService.stop(activity.applicationContext)
    }

    @JavascriptInterface
    fun isIgnoringBatteryOptimizations(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return true
        val pm = activity.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return true
        return pm.isIgnoringBatteryOptimizations(activity.packageName)
    }

    @JavascriptInterface
    fun requestIgnoreBatteryOptimizations(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return true
        activity.runOnUiThread {
            try {
                val intent = Intent(
                    Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                    Uri.parse("package:${activity.packageName}"),
                )
                activity.startActivity(intent)
            } catch (_: Exception) {
                try {
                    activity.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
                } catch (_: Exception) {
                    try {
                        activity.startActivity(
                            Intent(
                                Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                Uri.parse("package:${activity.packageName}"),
                            ),
                        )
                    } catch (_: Exception) {
                        // ignore
                    }
                }
            }
        }
        return true
    }

    private fun maybeRequestNotificationPermissionOnce() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
        if (ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS)
            == PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        val prefs = activity.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (prefs.getBoolean(KEY_ASKED_NOTIF, false)) return
        prefs.edit().putBoolean(KEY_ASKED_NOTIF, true).apply()
        activity.runOnUiThread {
            try {
                ActivityCompat.requestPermissions(
                    activity,
                    arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                    REQ_POST_NOTIF,
                )
            } catch (_: Exception) {
                // ignore
            }
        }
    }
}
