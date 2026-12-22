package com.pocketxterm.app

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import androidx.lifecycle.Lifecycle
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import app.tauri.plugin.PluginManager

/** Only explicit foreground terminal actions. Never resolve URIs or log clip content. */
@TauriPlugin
class TerminalClipboardPlugin(activity: Activity) : Plugin(AppPluginActivity(activity)) {
    private fun foreground(invoke: Invoke, action: (ClipboardManager) -> JSObject) {
        if (invoke.isContextual) { invoke.reject("Native command only"); return }
        Handler(Looper.getMainLooper()).post {
            try {
                val current = PluginManager.activity ?: error("No activity")
                check(current.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
                check(current.hasWindowFocus())
                invoke.resolve(action(current.getSystemService(ClipboardManager::class.java)))
            } catch (_: Exception) { invoke.reject("Clipboard unavailable") }
        }
    }

    @Command fun copy(invoke: Invoke) = foreground(invoke) { manager ->
        val text = invoke.getArgs().getString("text")
        require(text.isNotEmpty() && text.length <= 256 * 1024)
        val clip = ClipData.newPlainText("Terminal", text)
        clip.description.extras = PersistableBundle().apply {
            putBoolean("android.content.extra.IS_SENSITIVE", true)
        }
        manager.setPrimaryClip(clip)
        JSObject()
    }

    @Command fun paste(invoke: Invoke) = foreground(invoke) { manager ->
        val clip = manager.primaryClip
        val text = if (clip != null && clip.itemCount > 0) clip.getItemAt(0).text else null
        require(text == null || text.length <= 256 * 1024)
        JSObject().apply { put("text", text?.toString().orEmpty()) }
    }
}
