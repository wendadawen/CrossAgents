package dev.crossagents.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

/**
 * Foreground service keeping the Android process and native iroh QUIC session
 * alive while the app moves to the background.
 */
class KeepAliveService : Service() {
    companion object {
        private const val CHANNEL_ID = "crossagents_keepalive"
        private const val NOTIFICATION_ID = 41001
        private const val EXTRA_TITLE = "title"
        private const val EXTRA_TEXT = "text"
        private const val ACTION_STOP = "dev.crossagents.android.action.STOP_KEEPALIVE"

        enum class ServiceState { IDLE, STARTING, RUNNING }

        @Volatile
        var serviceState: ServiceState = ServiceState.IDLE
            private set

        @Volatile
        private var stopRequested: Boolean = false

        @Volatile
        private var latestTitle: String = "CrossAgents"

        @Volatile
        private var latestText: String = "已保持后台连接"

        val isRunning: Boolean
            get() = serviceState == ServiceState.RUNNING

        val isActive: Boolean
            get() = serviceState != ServiceState.IDLE

        fun startOrUpdate(context: Context, title: String, text: String): Boolean {
            val cleanTitle = title.ifBlank { "CrossAgents" }
            val cleanText = text.ifBlank { "已保持后台连接" }
            latestTitle = cleanTitle
            latestText = cleanText
            stopRequested = false
            if (serviceState == ServiceState.RUNNING) {
                updateNotificationOnly(context, cleanTitle, cleanText)
                return true
            }
            serviceState = ServiceState.STARTING
            val intent = Intent(context, KeepAliveService::class.java).apply {
                putExtra(EXTRA_TITLE, cleanTitle)
                putExtra(EXTRA_TEXT, cleanText)
            }
            return try {
                ContextCompat.startForegroundService(context, intent)
                true
            } catch (_: Exception) {
                serviceState = ServiceState.IDLE
                // Background start restrictions on Android 12+ may reject cold starts while hidden;
                // KeepAliveBridge retries cleanly on the next foreground resume.
                false
            }
        }

        fun updateNotificationOnly(context: Context, title: String, text: String) {
            latestTitle = title.ifBlank { "CrossAgents" }
            latestText = text.ifBlank { "已保持后台连接" }
            if (serviceState != ServiceState.RUNNING) return
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
            ensureChannel(nm)
            try {
                nm.notify(NOTIFICATION_ID, buildNotification(context, latestTitle, latestText))
            } catch (_: Exception) {
                // ignore if notification permission is denied
            }
        }

        fun refreshNotification(context: Context) {
            if (serviceState != ServiceState.RUNNING) return
            updateNotificationOnly(context, latestTitle, latestText)
        }

        fun stop(context: Context) {
            stopRequested = true
            serviceState = ServiceState.IDLE
            try {
                context.stopService(Intent(context, KeepAliveService::class.java))
            } catch (_: Exception) {
                // ignore
            }
        }

        private fun ensureChannel(nm: NotificationManager) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            if (nm.getNotificationChannel(CHANNEL_ID) != null) return
            val channel = NotificationChannel(
                CHANNEL_ID,
                "后台连接保活",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "切到后台时保持与 CrossAgents 中心电脑的连接"
                setShowBadge(false)
                enableVibration(false)
                setSound(null, null)
            }
            nm.createNotificationChannel(channel)
        }

        private fun buildNotification(context: Context, title: String, text: String): Notification {
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
            if (nm != null) ensureChannel(nm)

            val openIntent = Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            }
            val pendingFlags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            val pendingIntent = PendingIntent.getActivity(context, 0, openIntent, pendingFlags)

            return NotificationCompat.Builder(context, CHANNEL_ID)
                .setSmallIcon(R.drawable.ic_stat_crossagents)
                .setContentTitle(title)
                .setContentText(text)
                .setOngoing(true)
                .setSilent(true)
                .setOnlyAlertOnce(true)
                .setPriority(NotificationCompat.PRIORITY_LOW)
                .setCategory(NotificationCompat.CATEGORY_SERVICE)
                .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
                .setContentIntent(pendingIntent)
                .build()
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null) {
            serviceState = ServiceState.IDLE
            stopSelf()
            return START_NOT_STICKY
        }
        val title = intent.getStringExtra(EXTRA_TITLE)?.takeIf { it.isNotBlank() }
            ?: latestTitle.ifBlank { "CrossAgents" }
        val text = intent.getStringExtra(EXTRA_TEXT)?.takeIf { it.isNotBlank() }
            ?: latestText.ifBlank { "已保持后台连接" }
        latestTitle = title
        latestText = text
        val notification = buildNotification(this, title, text)
        val fgsType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING
        } else {
            0
        }
        try {
            ServiceCompat.startForeground(this, NOTIFICATION_ID, notification, fgsType)
        } catch (_: Exception) {
            serviceState = ServiceState.IDLE
            stopSelf()
            return START_NOT_STICKY
        }
        if (intent.action == ACTION_STOP || stopRequested) {
            serviceState = ServiceState.IDLE
            try {
                ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
            } catch (_: Exception) {
                // ignore
            }
            stopSelf()
            return START_NOT_STICKY
        }
        serviceState = ServiceState.RUNNING
        return START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        serviceState = ServiceState.IDLE
        stopSelf()
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        serviceState = ServiceState.IDLE
        try {
            ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        } catch (_: Exception) {
            // ignore
        }
        super.onDestroy()
    }
}
