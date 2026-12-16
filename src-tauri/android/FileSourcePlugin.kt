package com.pocketxterm.app

import android.app.Activity
import android.content.Intent
import android.database.Cursor
import android.net.Uri
import android.os.CancellationSignal
import android.provider.DocumentsContract
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

object FileSources {
    private val worker = Executors.newFixedThreadPool(2)
    private val initialized = AtomicBoolean(false)
    fun initialize(context: android.content.Context) {
        if (!initialized.compareAndSet(false, true)) return
        // No upload resumes automatically after process death. Revoke grants
        // left by a crash; the user chooses again for a new upload.
        for (grant in context.contentResolver.persistedUriPermissions) {
            try { context.contentResolver.releasePersistableUriPermission(grant.uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) } catch (_: Exception) {}
        }
    }
    private class Frame(val cursor: Cursor, val relative: String)
    private class Selection(val uri: Uri, val tree: Boolean, val name: String, val size: Long?, val context: android.content.Context) {
        val cancelled = AtomicBoolean(false)
        val claimed = AtomicBoolean(false)
        @Volatile var owner: String? = null
        val signal = CancellationSignal()
        val stack = java.util.concurrent.ConcurrentLinkedDeque<Frame>()
        var first = true
        var entries = 0
        fun close() {
            cancelled.set(true); signal.cancel()
            while (true) { val frame = stack.pollLast() ?: break; try { frame.cursor.close() } catch (_: Exception) {} }
        }
    }
    private val selections = ConcurrentHashMap<String, Selection>()
    private val columns = arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID, DocumentsContract.Document.COLUMN_DISPLAY_NAME, DocumentsContract.Document.COLUMN_MIME_TYPE, DocumentsContract.Document.COLUMN_SIZE)
    private fun name(value: String): String {
        require(value.isNotBlank() && value != "." && value != ".." && value.length <= 255 && value.none { it == '/' || it == '\\' || it.code < 32 || it.code == 127 })
        require(String(value.toByteArray(Charsets.UTF_8), Charsets.UTF_8) == value)
        return value
    }
    fun add(context: android.content.Context, uri: Uri, tree: Boolean): JSObject {
        require(selections.size < 8 && uri.scheme == "content")
        val app = context.applicationContext
        val document = if (tree) DocumentsContract.buildDocumentUriUsingTree(uri, DocumentsContract.getTreeDocumentId(uri)) else uri
        val cursor = app.contentResolver.query(document, columns, null, null, null) ?: error("Cannot read selection")
        val display: String
        val size: Long?
        cursor.use { require(it.moveToFirst()); display = name(it.getString(1)); size = if (it.isNull(3)) null else it.getLong(3).takeIf { n -> n >= 0 } }
        val id = UUID.randomUUID().toString()
        selections[id] = Selection(uri, tree, display, size, app)
        return JSObject().apply { put("id", id); put("name", display); put("directory", tree); put("size", size) }
    }
    fun claim(id: String, owner: String): JSObject {
        val selected = selections[id] ?: error("Selection expired")
        synchronized(selected) { check(!selected.cancelled.get() && selected.claimed.compareAndSet(false, true)); selected.owner = owner }
        return JSObject().apply { put("name", selected.name); put("size", if (selected.tree) null else selected.size) }
    }
    private fun children(selected: Selection, documentId: String, relative: String) {
        check(selected.stack.size < 32)
        val uri = DocumentsContract.buildChildDocumentsUriUsingTree(selected.uri, documentId)
        val cursor = selected.context.contentResolver.query(uri, columns, null, null, null, selected.signal) ?: error("Cannot read folder")
        if (selected.cancelled.get()) { cursor.close(); error("Cancelled") }
        selected.stack.addLast(Frame(cursor, relative))
    }
    fun next(id: String, owner: String): JSObject {
        val selected = selections[id] ?: error("Selection expired")
        check(selected.claimed.get() && selected.owner == owner && !selected.cancelled.get())
        if (selected.first) {
            selected.first = false
            if (!selected.tree) return file(selected, selected.uri, selected.name, selected.size)
            children(selected, DocumentsContract.getTreeDocumentId(selected.uri), selected.name)
            return JSObject().apply { put("kind", "directory"); put("relative", selected.name) }
        }
        while (true) {
            check(!selected.cancelled.get() && selected.entries < 100000)
            val frame = selected.stack.peekLast() ?: return JSObject().apply { put("kind", "end") }
            if (!frame.cursor.moveToNext()) { selected.stack.pollLast()?.cursor?.close(); continue }
            selected.entries++
            val relative = frame.relative + "/" + name(frame.cursor.getString(1))
            val documentId = frame.cursor.getString(0)
            if (frame.cursor.getString(2) == DocumentsContract.Document.MIME_TYPE_DIR) {
                children(selected, documentId, relative)
                return JSObject().apply { put("kind", "directory"); put("relative", relative) }
            }
            val size = if (frame.cursor.isNull(3)) null else frame.cursor.getLong(3).takeIf { it >= 0 }
            return file(selected, DocumentsContract.buildDocumentUriUsingTree(selected.uri, documentId), relative, size)
        }
    }
    private fun file(selected: Selection, uri: Uri, relative: String, size: Long?): JSObject {
        val descriptor = selected.context.contentResolver.openFileDescriptor(uri, "r", selected.signal) ?: error("Cannot open file")
        if (selected.cancelled.get()) { descriptor.close(); error("Cancelled") }
        val fd = descriptor.detachFd() // Ownership moves to Rust File; exactly one close.
        return JSObject().apply { put("kind", "file"); put("relative", relative); put("size", size); put("fd", fd) }
    }
    fun release(id: String, owner: String? = null) {
        val selected = selections[id] ?: return
        synchronized(selected) {
            if (selected.owner != owner || !selections.remove(id, selected)) return
            selected.cancelled.set(true)
        }
        selected.close()
        if (selections.values.none { it.uri == selected.uri }) {
            try { selected.context.contentResolver.releasePersistableUriPermission(selected.uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) } catch (_: Exception) {}
        }
    }
    fun releaseUnusedPermission(context: android.content.Context, uri: Uri) {
        if (selections.values.none { it.uri == uri }) {
            try { context.contentResolver.releasePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) } catch (_: Exception) {}
        }
    }
    fun execute(invoke: Invoke, action: () -> JSObject) {
        worker.execute {
            var result: JSObject? = null
            try { result = action(); invoke.resolve(result) }
            catch (_: Exception) {
                val fd = result?.optInt("fd", -1) ?: -1
                if (fd >= 0) try { android.os.ParcelFileDescriptor.adoptFd(fd).close() } catch (_: Exception) {}
                invoke.reject("Selected file or folder is unavailable")
            }
        }
    }
}

@TauriPlugin
class FileSourcePlugin(activity: Activity) : Plugin(AppPluginActivity(activity)) {
    private val context = activity.applicationContext
    init { FileSources.initialize(context) }
    @Command fun pick(invoke: Invoke) {
        val directory = invoke.getArgs().optBoolean("directory", false)
        val intent = Intent(if (directory) Intent.ACTION_OPEN_DOCUMENT_TREE else Intent.ACTION_OPEN_DOCUMENT).apply {
            if (!directory) { addCategory(Intent.CATEGORY_OPENABLE); type = "*/*" }
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
        }
        startActivityForResult(invoke, intent, "picked")
    }
    @ActivityCallback fun picked(invoke: Invoke, result: ActivityResult) {
        val uri = result.data?.data
        if (result.resultCode != Activity.RESULT_OK || uri == null) { invoke.resolve(JSObject().apply { put("cancelled", true) }); return }
        try { context.contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
        catch (_: Exception) { invoke.reject("This provider cannot grant background read access. Choose a document from Android Files."); return }
        FileSources.execute(invoke) {
            try { FileSources.add(context, uri, DocumentsContract.isTreeUri(uri)) }
            catch (error: Exception) { FileSources.releaseUnusedPermission(context, uri); throw error }
        }
    }
    @Command fun claim(invoke: Invoke) {
        if (invoke.isContextual) { invoke.reject("File content is native-only"); return }
        FileSources.execute(invoke) { FileSources.claim(invoke.getArgs().getString("id"), invoke.getArgs().getString("owner")) }
    }
    @Command fun next(invoke: Invoke) {
        if (invoke.isContextual) { invoke.reject("File content is native-only"); return }
        FileSources.execute(invoke) { FileSources.next(invoke.getArgs().getString("id"), invoke.getArgs().getString("owner")) }
    }
    @Command fun release(invoke: Invoke) {
        val id = invoke.getArgs().getString("id")
        FileSources.execute(invoke) { FileSources.release(id, invoke.getArgs().optString("owner", "").takeIf { it.isNotEmpty() }); JSObject() }
    }
}
