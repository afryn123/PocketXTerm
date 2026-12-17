package com.pocketxterm.local

import android.app.Service
import android.content.Intent
import android.os.*
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.ArrayDeque
import java.util.UUID
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/** Command name -> bundled executable in nativeLibraryDir. */
private val TOOLS = mapOf(
    "nano" to "libnano.so",
    "ssh" to "libssh.so",
    "scp" to "libscp.so",
    "ssh-keygen" to "libssh-keygen.so",
    "afr" to "libafr.so",
)

/** There is no root on Android; explain instead of failing with "not found". */
private const val SUDO = "#!/system/bin/sh\n" +
    "echo \"sudo: this terminal has no root access (Android apps cannot become root).\" >&2\n" +
    "echo \"Run the command without sudo. Packages install with: afr install <name>\" >&2\n" +
    "exit 1\n"

object NativePty {
    init { System.loadLibrary("localpty") }
    external fun open(home: String, cols: Int, rows: Int): IntArray?
    external fun read(fd: Int): ByteArray?
    external fun write(fd: Int, data: ByteArray): Int
    external fun resize(fd: Int, cols: Int, rows: Int)
    external fun terminate(pid: Int, fd: Int)
    external fun sweep()
}

/** Runs under com.pocketxterm.local's UID, with no access to the SSH vault. */
class ShellService : Service() {
    private class Shell(val id: String, val pid: Int, val fd: Int) {
        val running = AtomicBoolean(true)
        val closed = AtomicBoolean(false)
        val io = Any()
        val chunks = ArrayDeque<ByteArray>()
        var bytes = 0
        var end = 0L
        fun append(data: ByteArray) = synchronized(chunks) {
            chunks.addLast(data); bytes += data.size; end += data.size
            while (bytes > 256 * 1024) bytes -= chunks.removeFirst().size
        }
        fun read(cursor: Long): Bundle = synchronized(chunks) {
            val first = end - bytes
            val start = cursor.coerceIn(first, end)
            val count = minOf(32768L, end - start).toInt()
            val result = ByteArray(count)
            var position = first
            var written = 0
            for (chunk in chunks) {
                val offset = maxOf(0L, start - position).toInt()
                if (offset < chunk.size && written < count) {
                    val length = minOf(chunk.size - offset, count - written)
                    chunk.copyInto(result, written, offset, offset + length); written += length
                }
                position += chunk.size
            }
            Bundle().apply { putByteArray("data", result); putLong("cursor", start + written); putBoolean("gap", cursor < first); putBoolean("running", running.get()); putBoolean("eof", !running.get() && start + written >= end) }
        }
    }
    private val shells = linkedMapOf<String, Shell>()
    private var dirty = false
    private val readers = Executors.newFixedThreadPool(8)
    private var controller: IBinder? = null
    private var death: IBinder.DeathRecipient? = null
    private val main = Handler(Looper.getMainLooper())
    private val handler = Handler(Looper.getMainLooper()) { message ->
        val reply = message.replyTo ?: return@Handler true
        val result = try {
            val uid = packageManager.getApplicationInfo("com.pocketxterm.app", 0).uid
            check(message.sendingUid == uid || message.sendingUid == android.os.Process.myUid())
            val args = message.data
            when (message.what) {
                1 -> {
                    check(shells.values.count { !it.closed.get() } < 8) { "Session limit reached" }
                    val cols = args.getInt("cols", 80).coerceIn(1, 1000)
                    val rows = args.getInt("rows", 24).coerceIn(1, 1000)
                    val home = File(noBackupFilesDir, "home").apply { mkdirs() }
                    File(home, "tmp").mkdirs()
                    installProfile(home)
                    installTools(home)
                    val handle = NativePty.open(home.absolutePath, cols, rows) ?: error("PTY unavailable")
                    val shell = Shell("local-" + UUID.randomUUID(), handle[0], handle[1])
                    while (shells.size >= 16) { val old = shells.values.firstOrNull { it.closed.get() } ?: break; shells.remove(old.id) }
                    shells[shell.id] = shell
                    dirty = true
                    readers.execute {
                        try {
                            while (shell.running.get()) {
                                val data = NativePty.read(shell.fd) ?: break
                                if (data.isNotEmpty()) shell.append(data)
                            }
                        } finally {
                            shell.running.set(false)
                            synchronized(shell.io) { NativePty.terminate(shell.pid, shell.fd) }
                            shell.closed.set(true)
                            main.post { if (dirty && shells.values.all { it.closed.get() }) { dirty = false; NativePty.sweep() } }
                        }
                    }
                    watchController(reply.binder)
                    Bundle().apply { putString("id", shell.id); putInt("uid", android.os.Process.myUid()) }
                }
                2 -> {
                    val shell = shells[args.getString("id")] ?: error("Session not found")
                    val bytes = args.getByteArray("data") ?: byteArrayOf()
                    check(bytes.size <= 65536 && shell.running.get())
                    synchronized(shell.io) { check(shell.running.get() && NativePty.write(shell.fd, bytes) == bytes.size) { "Input backpressure" } }
                    Bundle()
                }
                3 -> {
                    val shell = shells[args.getString("id")] ?: error("Session not found")
                    synchronized(shell.io) {
                        if (shell.running.get()) NativePty.resize(shell.fd, args.getInt("cols").coerceIn(1, 1000), args.getInt("rows").coerceIn(1, 1000))
                    }
                    Bundle()
                }
                4 -> (shells[args.getString("id")] ?: error("Session not found")).read(args.getLong("cursor"))
                5 -> { shells[args.getString("id")]?.running?.set(false); Bundle() }
                6 -> { shells.values.forEach { it.running.set(false) }; Bundle() }
                7 -> Bundle().apply {
                    putString("sessions", JSONArray(shells.values.map { JSONObject().put("id", it.id).put("running", it.running.get()) }).toString())
                    putInt("uid", android.os.Process.myUid())
                    putInt("openResources", shells.values.count { !it.closed.get() })
                }
                else -> error("Unknown request")
            }.apply { putBoolean("ok", true) }
        } catch (_: Exception) { Bundle().apply { putBoolean("ok", false); putString("error", "Local shell request failed") } }
        try { reply.send(Message.obtain(null, message.what).apply { arg1 = message.arg1; data = result }) } catch (_: RemoteException) { closeAll() }
        true
    }
    private fun watchController(binder: IBinder) {
        if (controller === binder) return
        death?.let { old -> controller?.unlinkToDeath(old, 0) }
        val recipient = IBinder.DeathRecipient { handler.post { closeAll() } }
        try { binder.linkToDeath(recipient, 0); controller = binder; death = recipient } catch (_: RemoteException) { closeAll() }
    }
    /**
     * Copies the bundled shell profile to $HOME/.pocketxterm/mkshrc (loaded via
     * ENV, see pty.c). Rewritten only when the bundled copy changed. A failure
     * here must not block the shell: it then starts with Android's defaults.
     */
    private fun installProfile(home: File) {
        try {
            val dir = File(home, ".pocketxterm").apply { mkdirs() }
            val target = File(dir, "mkshrc")
            val bundled = assets.open("mkshrc").use { it.readBytes() }
            if (target.isFile && target.readBytes().contentEquals(bundled)) return
            val temp = File(dir, "mkshrc.tmp")
            temp.writeBytes(bundled)
            if (!temp.renameTo(target)) temp.delete()
        } catch (_: Exception) {}
    }
    /**
     * Links the bundled tools into $HOME/.pocketxterm/bin (first on PATH, see
     * pty.c). Android only lets apps execute files from nativeLibraryDir, so
     * the tools ship as lib*.so and get their real names through symlinks.
     * nativeLibraryDir changes on every update, so links are refreshed.
     */
    private fun installTools(home: File) {
        try {
            val bin = File(home, ".pocketxterm/bin").apply { mkdirs() }
            val libraries = File(applicationInfo.nativeLibraryDir)
            for ((name, library) in TOOLS) {
                val target = File(libraries, library)
                val link = File(bin, name)
                val current = try { android.system.Os.readlink(link.path) } catch (_: Exception) { null }
                if (!target.isFile) { link.delete(); continue }
                if (current != target.path) {
                    link.delete()
                    android.system.Os.symlink(target.path, link.path)
                }
            }
            val sudo = File(bin, "sudo")
            if (!sudo.isFile || sudo.readText() != SUDO) {
                sudo.writeText(SUDO)
                sudo.setExecutable(true, true)
            }
            // afr installs packages here (see afr-format PREFIX).
            File(filesDir, "usr/bin").mkdirs()
        } catch (_: Exception) {}
    }
    private fun closeAll() { shells.values.forEach { it.running.set(false) } }
    override fun onBind(intent: Intent): IBinder = Messenger(handler).binder
    override fun onUnbind(intent: Intent): Boolean { closeAll(); return false }
    override fun onDestroy() {
        closeAll(); readers.shutdown()
        death?.let { old -> controller?.unlinkToDeath(old, 0) }
        controller = null; death = null
        super.onDestroy()
    }
}
