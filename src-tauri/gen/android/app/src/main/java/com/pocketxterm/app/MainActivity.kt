package com.pocketxterm.app

import android.os.Bundle
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    TerminalLayout.install(this, webView)
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    // Reattach from the native session registry using a fresh WebView. A Wry
    // activity ID restored after its WebView was destroyed would stay blank.
    savedInstanceState?.remove("__wryActivityId")
    super.onCreate(savedInstanceState)
  }
}
