package com.pocketxterm.app

import android.app.Activity
import android.content.Context

/** Tauri's base Plugin retains its constructor Activity. Give application-scoped
 * plugins a context-only Activity so a destroyed UI/WebView cannot be retained.
 * UI commands use Invoke's origin or PluginManager's current live Activity. */
class AppPluginActivity(context: Context) : Activity() {
    init { attachBaseContext(context.applicationContext) }
}
