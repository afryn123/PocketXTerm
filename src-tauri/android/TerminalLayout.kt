package com.pocketxterm.app

import android.app.Activity
import android.graphics.Color
import android.view.View
import android.view.WindowManager
import android.webkit.WebView
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

/** Keep the entire WebView inside the usable screen, including the IME. */
object TerminalLayout {
    fun install(activity: Activity, webView: WebView) {
        activity.window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
        webView.settings.apply {
            setSupportZoom(false)
            builtInZoomControls = false
            displayZoomControls = false
            textZoom = 100
        }
        webView.isVerticalScrollBarEnabled = false
        webView.isHorizontalScrollBarEnabled = false

        val content = activity.findViewById<View>(android.R.id.content)
        content.setBackgroundColor(Color.rgb(13, 17, 23))
        val bars = WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
        val handled = bars or WindowInsetsCompat.Type.ime()
        ViewCompat.setOnApplyWindowInsetsListener(content) { view, windowInsets ->
            val system = windowInsets.getInsets(bars)
            val keyboard = windowInsets.getInsets(WindowInsetsCompat.Type.ime())
            view.setPadding(system.left, system.top, system.right, maxOf(system.bottom, keyboard.bottom))
            // The native container already shrinks the WebView. Forward zero
            // dimensions so modern WebViews do not apply the same inset twice.
            WindowInsetsCompat.Builder(windowInsets)
                .setInsets(handled, Insets.NONE)
                .build()
        }
        ViewCompat.requestApplyInsets(content)
    }
}
