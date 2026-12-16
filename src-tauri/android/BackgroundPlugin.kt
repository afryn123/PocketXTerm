package com.pocketxterm.app

import android.Manifest
import android.app.*
import android.content.*
import android.content.pm.PackageManager
import android.os.*
import androidx.core.app.NotificationCompat
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONObject

object NativeBridge {
    @JvmStatic external fun snapshot(): String
    @JvmStatic external fun setLocalCount(count: Int)
    @JvmStatic external fun suspendUi()
    @JvmStatic external fun stopAll()
    @JvmStatic external fun cancelAllTransfers()
    @JvmStatic external fun transferReady(ready: Boolean)
    @JvmStatic external fun cancelTransfer(id: String)
    @JvmStatic external fun finishIdle(explicitExit: Boolean)
}

@TauriPlugin
class BackgroundPlugin(activity: Activity) : Plugin(AppPluginActivity(activity)) {
    private val context = activity.applicationContext
    @Command fun start(invoke: Invoke) {
        if (invoke.isContextual) { invoke.reject("Background control is native-only"); return }
        Handler(Looper.getMainLooper()).post {
            try {
                val current = app.tauri.plugin.PluginManager.activity ?: error("Open the app first")
                if (Build.VERSION.SDK_INT >= 33 && current.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                    current.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 410)
                }
                if (invoke.getArgs().optBoolean("transfer", false) && Build.VERSION.SDK_INT >= 34) TransferJobService.schedule(context)
                else BackgroundService.ensure(context)
                invoke.resolve(JSObject())
            } catch (_: Exception) { invoke.reject("Could not start background work; keep the app open and retry") }
        }
    }
    override fun onPause(activity: androidx.appcompat.app.AppCompatActivity) {
        NativeBridge.suspendUi()
    }
}

/** Application context only. No Activity, WebView, credentials, or file paths retained. */
class BackgroundService : Service() {
    private val handler = Handler(Looper.getMainLooper())
    private var explicitExit = false
    private var idleTicks = 0
    private val childNotifications = mutableSetOf<Int>()
    private val tick = object : Runnable {
        override fun run() {
            try {
                val state = JSONObject(NativeBridge.snapshot())
                LocalBridge.refreshCount()
                val transfers = state.getJSONArray("transfers")
                val sessions = state.getInt("sessions") + state.getInt("local")
                var active = 0
                val seen = mutableSetOf<Int>()
                val notifications = getSystemService(NotificationManager::class.java)
                for (i in 0 until transfers.length()) {
                    val job = transfers.getJSONObject(i)
                    if (job.getString("state") !in arrayOf("queued", "connecting", "transferring", "cancelling")) continue
                    active++
                    if (Build.VERSION.SDK_INT >= 34) continue // UIDT owns transfer notifications.
                    val id = 2000 + (job.getString("id").hashCode() and 0x3fffffff)
                    seen.add(id)
                    val total = job.optLong("totalBytes", 0)
                    val done = job.optLong("bytesSent", 0)
                    val percent = if (total > 0) ((done.toDouble() / total) * 100).toInt().coerceIn(0, 99) else 0
                    val cancelIntent = Intent(this@BackgroundService, BackgroundService::class.java).setAction(CANCEL).putExtra("job", job.getString("id"))
                    val cancel = PendingIntent.getService(this@BackgroundService, id, cancelIntent, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
                    val notification = base("File transfer", "${job.getInt("filesDone")} files · ${done / 1024} KiB sent")
                        .setProgress(100, percent, total <= 0).addAction(0, "Cancel", cancel).build()
                    notifications.notify(id, notification)
                }
                for (id in childNotifications - seen) notifications.cancel(id)
                childNotifications.clear(); childNotifications.addAll(seen)
                notifications.notify(MAIN, base("PocketXTerm is running", "$sessions sessions · $active transfers")
                    .addAction(0, "Stop all", action(STOP, 2)).build())
                idleTicks = if (sessions + active + state.optInt("auth", 0) == 0) idleTicks + 1 else 0
                if (idleTicks >= 2) {
                    stopForeground(STOP_FOREGROUND_REMOVE); stopSelf()
                    NativeBridge.finishIdle(explicitExit)
                    return
                }
            } catch (_: Exception) {
                // Never log state/payloads. A transient JNI/UI recreation is retried.
            }
            handler.postDelayed(this, 1000)
        }
    }
    private fun action(action: String, request: Int) = PendingIntent.getService(this, request,
        Intent(this, BackgroundService::class.java).setAction(action), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    private fun base(title: String, text: String): NotificationCompat.Builder {
        val open = PendingIntent.getActivity(this, 1, Intent(this, MainActivity::class.java), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        return NotificationCompat.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_terminal_notification)
            .setContentTitle(title).setContentText(text).setContentIntent(open).setOnlyAlertOnce(true)
            .setOngoing(true).setSilent(true).setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
    }
    override fun onCreate() {
        super.onCreate()
        if (Build.VERSION.SDK_INT >= 26) getSystemService(NotificationManager::class.java)
            .createNotificationChannel(NotificationChannel(CHANNEL, "Sessions and transfers", NotificationManager.IMPORTANCE_LOW))
        val notification = base("PocketXTerm is running", "Starting background work…").addAction(0, "Stop all", action(STOP, 2)).build()
        if (Build.VERSION.SDK_INT >= 34) startForeground(MAIN, notification, android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        else startForeground(MAIN, notification)
        if (Build.VERSION.SDK_INT < 34) NativeBridge.transferReady(true)
        handler.post(tick)
    }
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            STOP -> { explicitExit = true; NativeBridge.stopAll(); LocalBridge.closeAll() }
            CANCEL -> intent.getStringExtra("job")?.let { NativeBridge.cancelTransfer(it) }
        }
        return START_NOT_STICKY
    }
    override fun onDestroy() {
        if (Build.VERSION.SDK_INT < 34) NativeBridge.transferReady(false)
        handler.removeCallbacksAndMessages(null)
        val notifications = getSystemService(NotificationManager::class.java)
        childNotifications.forEach { notifications.cancel(it) }
        childNotifications.clear()
        super.onDestroy()
    }
    override fun onBind(intent: Intent?) = null
    override fun onTimeout(startId: Int, fgsType: Int) {
        NativeBridge.stopAll(); LocalBridge.closeAll(); stopForeground(STOP_FOREGROUND_REMOVE); stopSelf()
    }
    companion object {
        private const val CHANNEL = "pocketxterm.work.v1"
        private const val MAIN = 1101
        private const val STOP = "com.pocketxterm.app.STOP_ALL"
        private const val CANCEL = "com.pocketxterm.app.CANCEL_TRANSFER"
        fun ensure(context: Context) {
            val intent = Intent(context, BackgroundService::class.java)
            if (Build.VERSION.SDK_INT >= 26) context.startForegroundService(intent) else context.startService(intent)
        }
    }
}
