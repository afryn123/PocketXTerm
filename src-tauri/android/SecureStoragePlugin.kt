package com.pocketxterm.app

import android.app.Activity
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.view.View
import android.webkit.WebView
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.security.KeyStore
import java.util.concurrent.Executors
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** No JS-facing decryption API: only context-free calls from Rust are accepted. */
@TauriPlugin
class SecureStoragePlugin(activity: Activity) : Plugin(AppPluginActivity(activity)) {
    private val context = activity.applicationContext
    private val worker = Executors.newSingleThreadExecutor()
    private val alias = "com.pocketxterm.app.connections.v1"

    override fun load(webView: WebView) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            webView.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        }
        @Suppress("DEPRECATION")
        webView.settings.saveFormData = false
    }

    private fun nativeOnly(invoke: Invoke): Boolean {
        if (invoke.isContextual) {
            invoke.reject("Secure storage is native-only")
            return false
        }
        return true
    }

    @Command
    fun storageDirectory(invoke: Invoke) {
        if (!nativeOnly(invoke)) return
        // Android removes this private directory and this app's Keystore keys
        // on uninstall. noBackupFilesDir is also excluded from backup/transfer.
        val path = File(context.noBackupFilesDir, "connection-vault")
        val result = JSObject()
        result.put("path", path.absolutePath)
        invoke.resolve(result)
    }

    @Synchronized
    private fun key(create: Boolean): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(alias, null) as? SecretKey)?.let { return it }
        check(create) { "Encryption key is unavailable" }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setRandomizedEncryptionRequired(true)
            .setKeySize(256)
            .build())
        return generator.generateKey()
    }

    @Command
    fun seal(invoke: Invoke) {
        if (!nativeOnly(invoke)) return
        worker.execute {
            var plaintext: ByteArray? = null
            try {
                val args = invoke.getArgs()
                val context = args.getString("context")
                plaintext = args.getString("data").toByteArray(Charsets.UTF_8)
                require(plaintext.size <= 512 * 1024)
                val cipher = Cipher.getInstance("AES/GCM/NoPadding")
                cipher.init(Cipher.ENCRYPT_MODE, key(true))
                cipher.updateAAD("PocketXterm:v1:$context".toByteArray(Charsets.UTF_8))
                val sealed = byteArrayOf(1) + cipher.iv + cipher.doFinal(plaintext)
                val result = JSObject()
                result.put("data", Base64.encodeToString(sealed, Base64.NO_WRAP))
                invoke.resolve(result)
            } catch (_: Exception) {
                // Never pass an exception or request body to Tauri's logger.
                invoke.reject("Secure storage is unavailable")
            } finally {
                plaintext?.fill(0)
            }
        }
    }

    @Command
    fun open(invoke: Invoke) {
        if (!nativeOnly(invoke)) return
        worker.execute {
            var plaintext: ByteArray? = null
            try {
                val args = invoke.getArgs()
                val context = args.getString("context")
                val encoded = args.getString("data")
                require(encoded.length <= 1024 * 1024)
                val sealed = Base64.decode(encoded, Base64.NO_WRAP)
                require(sealed.size >= 29 && sealed[0] == 1.toByte())
                val cipher = Cipher.getInstance("AES/GCM/NoPadding")
                cipher.init(Cipher.DECRYPT_MODE, key(false), GCMParameterSpec(128, sealed.copyOfRange(1, 13)))
                cipher.updateAAD("PocketXterm:v1:$context".toByteArray(Charsets.UTF_8))
                plaintext = cipher.doFinal(sealed, 13, sealed.size - 13)
                val result = JSObject()
                result.put("data", String(plaintext, Charsets.UTF_8))
                invoke.resolve(result)
            } catch (_: Exception) {
                invoke.reject("Secure storage is unavailable")
            } finally {
                plaintext?.fill(0)
            }
        }
    }

    // This worker belongs to the vault, not to an individual UI Activity.
}
