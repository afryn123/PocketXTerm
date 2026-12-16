package com.pocketxterm.app

import android.app.*
import android.app.job.*
import android.content.*
import android.os.*
import androidx.core.app.NotificationCompat
import org.json.JSONObject

/** Android 14+ user-initiated transfer: independent of terminal FGS lifetime. */
@android.annotation.TargetApi(34)
class TransferJobService : JobService() {
    private val handler = Handler(Looper.getMainLooper())
    private var parameters: JobParameters? = null
    private val notifications = mutableSetOf<Int>()
    private val tick = object : Runnable {
        override fun run() {
            val params = parameters ?: return
            try {
                val jobs = JSONObject(NativeBridge.snapshot()).getJSONArray("transfers")
                val manager = getSystemService(NotificationManager::class.java)
                val seen = mutableSetOf<Int>()
                var count = 0
                for (i in 0 until jobs.length()) {
                    val job = jobs.getJSONObject(i)
                    if (job.getString("state") !in arrayOf("queued", "connecting", "transferring", "cancelling")) continue
                    count++
                    val id = 2000 + (job.getString("id").hashCode() and 0x3fffffff)
                    seen.add(id)
                    val cancel = PendingIntent.getBroadcast(this@TransferJobService, id, Intent(this@TransferJobService, WorkActionReceiver::class.java).setAction(WorkActionReceiver.CANCEL).putExtra("job", job.getString("id")), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
                    val total = job.optLong("totalBytes", 0); val done = job.optLong("bytesSent", 0)
                    val progress = if (total > 0) ((done.toDouble() / total) * 100).toInt().coerceIn(0, 99) else 0
                    manager.notify(id, base("${job.getInt("filesDone")} files · ${done / 1024} KiB sent").setProgress(100, progress, total <= 0).addAction(0, "Cancel", cancel).build())
                }
                (notifications - seen).forEach { manager.cancel(it) }; notifications.clear(); notifications.addAll(seen)
                setNotification(params, SUMMARY, base("$count transfers running").build(), JOB_END_NOTIFICATION_POLICY_REMOVE)
                if (count == 0) { parameters = null; NativeBridge.transferReady(false); jobFinished(params, false); NativeBridge.finishIdle(false); return }
            } catch (_: Throwable) { parameters = null; jobFinished(params, false); return }
            handler.postDelayed(this, 1000)
        }
    }
    private fun base(text: String): NotificationCompat.Builder {
        val open = PendingIntent.getActivity(this, 1, Intent(this, MainActivity::class.java), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        return NotificationCompat.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_terminal_notification).setContentTitle("PocketXTerm file transfer").setContentText(text)
            .setContentIntent(open).setOngoing(true).setOnlyAlertOnce(true).setSilent(true).setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
    }
    override fun onStartJob(params: JobParameters): Boolean {
        getSystemService(NotificationManager::class.java).createNotificationChannel(NotificationChannel(CHANNEL, "File transfers", NotificationManager.IMPORTANCE_LOW))
        parameters = params; NativeBridge.transferReady(true); setNotification(params, SUMMARY, base("Starting transfers…").build(), JOB_END_NOTIFICATION_POLICY_REMOVE); handler.post(tick); return true
    }
    override fun onStopJob(params: JobParameters): Boolean {
        parameters = null; handler.removeCallbacksAndMessages(null)
        try { NativeBridge.transferReady(false); NativeBridge.cancelAllTransfers() } catch (_: Throwable) {}
        cleanNotifications(); return false
    }
    private fun cleanNotifications() { val manager = getSystemService(NotificationManager::class.java); notifications.forEach { manager.cancel(it) }; notifications.clear() }
    override fun onDestroy() { handler.removeCallbacksAndMessages(null); cleanNotifications(); super.onDestroy() }
    companion object {
        private const val JOB = 4101
        private const val SUMMARY = 4102
        private const val CHANNEL = "pocketxterm.transfer.v1"
        fun schedule(context: Context) {
            val scheduler = context.getSystemService(JobScheduler::class.java)
            if (scheduler.getPendingJob(JOB) != null) return
            val job = JobInfo.Builder(JOB, ComponentName(context, TransferJobService::class.java)).setUserInitiated(true).setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY).build()
            check(scheduler.schedule(job) == JobScheduler.RESULT_SUCCESS)
        }
    }
}

class WorkActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        try { if (intent.action == CANCEL) intent.getStringExtra("job")?.let { NativeBridge.cancelTransfer(it) } }
        catch (_: Throwable) { context.getSystemService(NotificationManager::class.java).cancelAll() }
    }
    companion object { const val CANCEL = "com.pocketxterm.app.CANCEL_UIDT_TRANSFER" }
}
