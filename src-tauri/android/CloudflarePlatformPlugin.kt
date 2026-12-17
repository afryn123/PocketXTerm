package com.pocketxterm.app

import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.net.Uri
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Handler
import android.os.Looper
import android.os.Build
import android.provider.Settings
import androidx.lifecycle.Lifecycle
import androidx.core.app.NotificationCompat
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/** Rust constructs login URLs; browser and WARP credentials never enter WebView. */
@TauriPlugin
class CloudflarePlatformPlugin(activity: Activity) : Plugin(AppPluginActivity(activity)) {
    private val context = activity.applicationContext
    @Command fun warpReady(invoke: Invoke) {
        if (invoke.isContextual) { invoke.reject("Cloudflare platform commands are native-only"); return }
        try {
            val manager = context.getSystemService(ConnectivityManager::class.java)
            val capabilities = manager.getNetworkCapabilities(manager.activeNetwork)
            invoke.resolve(JSObject().apply { put("vpnActive", capabilities?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true) })
        } catch (_: Exception) { invoke.reject("VPN routing could not be checked") }
    }
    @Command fun attention(invoke: Invoke) {
        if (invoke.isContextual) { invoke.reject("Cloudflare platform commands are native-only"); return }
        try {
            val channel = "pocketxterm.cloudflare.v1"
            val manager = context.getSystemService(NotificationManager::class.java)
            if (Build.VERSION.SDK_INT >= 26) manager.createNotificationChannel(NotificationChannel(channel, "Cloudflare sign-in", NotificationManager.IMPORTANCE_DEFAULT))
            val open = PendingIntent.getActivity(context, 4103, Intent(context, MainActivity::class.java), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
            manager.notify(4103, NotificationCompat.Builder(context, channel).setSmallIcon(R.drawable.ic_terminal_notification)
                .setContentTitle("Cloudflare sign-in required").setContentText("Open PocketXterm to sign in and retry the upload.")
                .setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setAutoCancel(true).setOnlyAlertOnce(true).setContentIntent(open).build())
            invoke.resolve(JSObject())
        } catch (_: Exception) { invoke.reject("Sign-in notification could not be displayed") }
    }
    @Command fun signedIn(invoke: Invoke) {
        if (invoke.isContextual) { invoke.reject("Cloudflare platform commands are native-only"); return }
        try {
            val channel = "pocketxterm.cloudflare.done.v1"
            val manager = context.getSystemService(NotificationManager::class.java)
            if (Build.VERSION.SDK_INT >= 26) manager.createNotificationChannel(NotificationChannel(channel, "Cloudflare sign-in complete", NotificationManager.IMPORTANCE_HIGH))
            val intent = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)
            val open = PendingIntent.getActivity(context, 4104, intent, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
            manager.notify(4104, NotificationCompat.Builder(context, channel).setSmallIcon(R.drawable.ic_terminal_notification)
                .setContentTitle("Cloudflare sign-in complete").setContentText("Tap to return to your terminal.")
                .setPriority(NotificationCompat.PRIORITY_HIGH).setCategory(NotificationCompat.CATEGORY_STATUS)
                .setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setAutoCancel(true).setTimeoutAfter(120_000).setContentIntent(open).build())
            invoke.resolve(JSObject())
        } catch (_: Exception) { invoke.reject("Sign-in notification could not be displayed") }
    }
    @Command fun browser(invoke: Invoke) = launch(invoke) { current ->
        val uri = Uri.parse(invoke.getArgs().getString("url"))
        require(uri.scheme == "https" && uri.host != null && uri.userInfo == null && uri.port == -1 && uri.path == "/cdn-cgi/access/cli")
        current.startActivity(Intent(Intent.ACTION_VIEW, uri).addCategory(Intent.CATEGORY_BROWSABLE))
    }
    @Command fun warp(invoke: Invoke) = launch(invoke) { current ->
        // Let the official client own enrollment and VPN routing. No embedded VPN.
        val packages = arrayOf("com.cloudflare.cloudflareoneagent", "com.cloudflare.onedotonedotonedotone")
        val intent = packages.firstNotNullOfOrNull { current.packageManager.getLaunchIntentForPackage(it) }
            ?: Intent(Settings.ACTION_VPN_SETTINGS)
        current.startActivity(intent)
    }
    private fun launch(invoke: Invoke, action: (androidx.appcompat.app.AppCompatActivity) -> Unit) {
        if (invoke.isContextual) { invoke.reject("Cloudflare platform commands are native-only"); return }
        Handler(Looper.getMainLooper()).post {
            try {
                val current = app.tauri.plugin.PluginManager.activity ?: error("Open the app")
                check(current.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
                action(current)
                invoke.resolve(JSObject())
            } catch (_: Exception) { invoke.reject("Open the app to continue Cloudflare authentication") }
        }
    }
}
