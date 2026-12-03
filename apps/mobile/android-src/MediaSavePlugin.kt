package dev.crossagents.android

import android.app.Activity
import android.content.Intent
import android.os.SystemClock
import android.provider.DocumentsContract
import android.util.Base64
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.util.UUID

@InvokeArg
class MediaSaveBegin {
    lateinit var name: String
    lateinit var mime: String
    var size: Long = -1
}

@InvokeArg
class MediaSaveAppend {
    lateinit var id: String
    var offset: Long = -1
    lateinit var data: String
}

@InvokeArg
class MediaSaveId {
    lateinit var id: String
}

/** Stages bounded chunks privately, then copies to the document selected through SAF. */
@TauriPlugin
class MediaSavePlugin(private val activity: Activity) : Plugin(activity) {
    private data class Pending(
        val id: String, val file: File, val name: String, val mime: String, val size: Long,
        var received: Long = 0, var touched: Long = SystemClock.elapsedRealtime(),
        var finishing: Boolean = false,
    )

    private val staging = File(activity.cacheDir, "media-save")
    private var pending: Pending? = null

    init {
        // This directory is private to this plugin. Discard interrupted downloads on app restart.
        staging.deleteRecursively()
        staging.mkdirs()
    }

    @Synchronized
    @Command
    fun begin(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(MediaSaveBegin::class.java)
            val previous = pending
            if (previous != null && !previous.finishing && SystemClock.elapsedRealtime() - previous.touched > 600_000) {
                clear(previous)
            }
            check(pending == null) { "已有文件正在保存" }
            require(args.size in 0..50L * 1024 * 1024) { "文件大小超出保存限制" }
            val name = args.name.substringAfterLast('/').substringAfterLast('\\')
                .filter { !it.isISOControl() }.trim()
            require(name.isNotEmpty() && name != "." && name != "..") { "文件名无效" }
            val mime = args.mime.takeIf { it.matches(Regex("[a-zA-Z0-9.+_-]+/[a-zA-Z0-9.+_-]+")) }
                ?: "application/octet-stream"
            val file = File.createTempFile("media-", ".part", staging)
            val item = Pending(UUID.randomUUID().toString(), file, name, mime, args.size)
            pending = item
            invoke.resolve(JSObject().put("id", item.id))
        } catch (error: Exception) {
            invoke.reject(error.message ?: "无法准备文件保存")
        }
    }

    @Synchronized
    @Command
    fun append(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(MediaSaveAppend::class.java)
            val item = requirePending(args.id)
            check(!item.finishing && args.offset == item.received) { "文件分块位置错误" }
            require(args.data.length <= 350_000) { "文件分块过大" }
            val bytes = Base64.decode(args.data, Base64.NO_WRAP)
            require(bytes.isNotEmpty() && bytes.size <= 256 * 1024 && item.received + bytes.size <= item.size) { "文件分块大小错误" }
            item.file.appendBytes(bytes)
            item.received += bytes.size
            item.touched = SystemClock.elapsedRealtime()
            invoke.resolve()
        } catch (error: Exception) {
            invoke.reject(error.message ?: "写入文件失败")
        }
    }

    @Command
    fun finish(invoke: Invoke) {
        val item = try {
            val args = invoke.parseArgs(MediaSaveId::class.java)
            synchronized(this) {
                val current = requirePending(args.id)
                check(!current.finishing && current.received == current.size && current.file.length() == current.size) { "文件尚未完整写入" }
                current.finishing = true
                current
            }
        } catch (error: Exception) {
            invoke.reject(error.message ?: "文件传输不完整")
            return
        }
        try {
            val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = item.mime
                putExtra(Intent.EXTRA_TITLE, item.name)
            }
            startActivityForResult(invoke, intent, "saveResult")
        } catch (error: Exception) {
            clear(item)
            invoke.reject(error.message ?: "无法打开系统保存窗口")
        }
    }

    @ActivityCallback
    fun saveResult(invoke: Invoke, result: ActivityResult) {
        val id = runCatching { invoke.parseArgs(MediaSaveId::class.java).id }.getOrNull()
        val item = synchronized(this) { pending?.takeIf { it.id == id && it.finishing } }
        if (item == null) {
            invoke.reject("文件保存已中断")
            return
        }
        if (result.resultCode == Activity.RESULT_CANCELED) {
            clear(item)
            invoke.resolve(JSObject().put("saved", false))
            return
        }
        val uri = result.data?.data
        if (result.resultCode != Activity.RESULT_OK || uri == null || uri.scheme != "content") {
            clear(item)
            invoke.reject("未能选择保存位置")
            return
        }
        // A cloud-backed SAF document may take time to write; keep the activity responsive.
        Thread {
            try {
                val resolver = activity.contentResolver
                val output = resolver.openOutputStream(uri, "w") ?: error("无法写入所选文件")
                output.use { target ->
                    item.file.inputStream().use { source ->
                        check(source.copyTo(target) == item.size) { "文件写入不完整" }
                    }
                }
                clear(item)
                invoke.resolve(JSObject().put("saved", true))
            } catch (error: Exception) {
                // ACTION_CREATE_DOCUMENT creates a new document; remove an incomplete output if possible.
                runCatching { DocumentsContract.deleteDocument(activity.contentResolver, uri) }
                clear(item)
                invoke.reject(error.message ?: "保存文件失败")
            }
        }.start()
    }

    @Synchronized
    @Command
    fun abort(invoke: Invoke) {
        try {
            val args = invoke.parseArgs(MediaSaveId::class.java)
            pending?.takeIf { it.id == args.id && !it.finishing }?.let { clear(it) }
            invoke.resolve()
        } catch (error: Exception) {
            invoke.reject(error.message ?: "无法取消文件保存")
        }
    }

    private fun requirePending(id: String): Pending = pending?.takeIf { it.id == id }
        ?: error("文件保存会话已失效")

    @Synchronized
    private fun clear(item: Pending) {
        if (pending === item) pending = null
        item.file.delete()
    }
}
