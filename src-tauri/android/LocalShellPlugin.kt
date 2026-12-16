package com.pocketxterm.app

import android.app.Activity
import android.content.*
import android.content.pm.PackageManager
import android.os.*
import android.util.Base64
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import java.util.concurrent.atomic.AtomicInteger

/** Application-scoped Binder bridge. Pending replies have strict bounds/timeouts. */
object LocalBridge {
    private val handler = Handler(Looper.getMainLooper())
    private var context: Context? = null
    private var remote: Messenger? = null
    private var binding = false
    private val sequence = AtomicInteger(0)
    private val waiting = linkedMapOf<Int, Pair<Message, (Bundle?) -> Unit>>()
    private val sessions = mutableSetOf<String>()
    private val replies = Messenger(Handler(Looper.getMainLooper()) { message ->
        val callback = waiting.remove(message.arg1)?.second
        if (message.data.getBoolean("ok")) {
            if (message.what == 1) message.data.getString("id")?.let { sessions.add(it) }
            if (message.what == 7) {
                val list = JSONArray(message.data.getString("sessions", "[]"))
                sessions.clear()
                for (i in 0 until list.length()) { val item = list.getJSONObject(i); if (item.getBoolean("running")) sessions.add(item.getString("id")) }
            }
            NativeBridge.setLocalCount(sessions.size)
        }
        callback?.invoke(message.data)
        true
    })
    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, binder: IBinder) {
            remote = Messenger(binder); binding = false
            for ((_, pair) in waiting.toMap()) { try { remote?.send(pair.first) } catch (_: RemoteException) { disconnect() } }
        }
        override fun onServiceDisconnected(name: ComponentName) { disconnect() }
        override fun onBindingDied(name: ComponentName) { disconnect() }
        override fun onNullBinding(name: ComponentName) { disconnect() }
    }
    private fun disconnect() {
        remote = null; binding = false; sessions.clear(); NativeBridge.setLocalCount(0)
        val callbacks = waiting.values.map { it.second }; waiting.clear(); callbacks.forEach { it(null) }
        try { context?.unbindService(connection) } catch (_: Exception) {}
    }
    fun refreshCount() { if (remote != null) request(context, 7, Bundle()) {} }
    fun closeAll() = handler.post { request(context, 6, Bundle()) { request(context, 7, Bundle()) {} } }
    fun request(ctx: Context?, command: Int, args: Bundle, callback: (Bundle?) -> Unit) {
        if (Looper.myLooper() != Looper.getMainLooper()) { handler.post { request(ctx, command, args, callback) }; return }
        if (ctx != null) context = ctx.applicationContext
        val app = context
        if (app == null || waiting.size >= 32) { callback(null); return }
        // Same signing certificate plus exact companion package; no shared UID.
        if (app.packageManager.checkSignatures(app.packageName, "com.pocketxterm.local") != PackageManager.SIGNATURE_MATCH) { callback(null); return }
        val id = sequence.incrementAndGet()
        val message = Message.obtain(null, command).apply { arg1 = id; data = args; replyTo = replies }
        waiting[id] = message to callback
        handler.postDelayed({ waiting.remove(id)?.second?.invoke(null) }, 5000)
        try {
            remote?.let { it.send(message); return }
            if (!binding) {
                binding = true
                val intent = Intent().setComponent(ComponentName("com.pocketxterm.local", "com.pocketxterm.local.ShellService"))
                if (!app.bindService(intent, connection, Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT)) disconnect()
            }
        } catch (_: Exception) { disconnect() }
    }
}

@TauriPlugin
class LocalShellPlugin(activity: Activity) : Plugin(AppPluginActivity(activity)) {
    private val context = activity.applicationContext
    @Command fun call(invoke: Invoke) {
        try {
            val args = invoke.getArgs()
            val command = args.getInt("command")
            require(command in 1..7)
            val data = Bundle().apply {
                putString("id", args.optString("id"))
                putInt("cols", args.optInt("cols", 80)); putInt("rows", args.optInt("rows", 24))
                putLong("cursor", args.optLong("cursor", 0))
                val encoded = args.optString("data", "")
                require(encoded.length <= 90000)
                putByteArray("data", Base64.decode(encoded, Base64.NO_WRAP))
            }
            if (command == 1) BackgroundService.ensure(context)
            LocalBridge.request(context, command, data) { response ->
                if (response == null || !response.getBoolean("ok")) invoke.reject("Local shell unavailable. Install the matching PocketXTerm Local Shell companion APK.")
                else {
                    val result = JSObject()
                    result.put("id", response.getString("id"))
                    result.put("uid", response.getInt("uid"))
                    result.put("cursor", response.getLong("cursor"))
                    result.put("gap", response.getBoolean("gap"))
                    result.put("running", response.getBoolean("running"))
                    result.put("eof", response.getBoolean("eof"))
                    result.put("sessions", JSONArray(response.getString("sessions", "[]")))
                    result.put("data", Base64.encodeToString(response.getByteArray("data") ?: byteArrayOf(), Base64.NO_WRAP))
                    invoke.resolve(result)
                    if (command == 5 || command == 6) LocalBridge.request(context, 7, Bundle()) {}
                }
            }
        } catch (_: Exception) { invoke.reject("Local shell request failed") }
    }
}
