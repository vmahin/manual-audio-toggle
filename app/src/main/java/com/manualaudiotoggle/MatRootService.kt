package com.manualaudiotoggle

import android.content.Intent
import android.os.Build
import android.os.IBinder
import com.topjohnwu.superuser.ipc.RootService
import org.json.JSONObject
import java.io.BufferedReader
import java.io.BufferedWriter
import java.io.File
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.util.ArrayDeque
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

class MatRootService : RootService() {

    private class DaemonInstance(
        val gen: Long,
        val process: Process,
        val writer: BufferedWriter,
        val stdoutQueue: LinkedBlockingQueue<String>,
        val stderrTail: ArrayDeque<String>
    ) {
        companion object {
            const val EOF_SENTINEL = "\u0000MAT_EOF\u0000"
        }

        fun tailStderr(): String {
            synchronized(stderrTail) {
                return if (stderrTail.isEmpty()) "" else stderrTail.joinToString(" | ")
            }
        }
    }

    private val rpcLock = Any()
    private val procLock = Any()
    private val genCounter = AtomicLong(1L)

    @Volatile
    private var currentDaemon: DaemonInstance? = null

    @Volatile
    private var lastSpawnFailure: String? = null

    @Volatile
    private var nextAllowedSpawnAtMs: Long = 0L

    private var consecutiveSpawnFailures: Int = 0

    private val binder = object : IMatRootInterface.Stub() {
        override fun sendRpcRequest(jsonRequest: String): String {
            val reqId = extractId(jsonRequest)
            val method = extractMethod(jsonRequest)
            val timeoutMs = when (method) {
                "set_state", "restart_audioserver", "recover_stock" -> 25_000L
                else -> 10_000L
            }

            synchronized(rpcLock) {
                val daemon = ensureDaemonRunning()
                    ?: return rpcErr(reqId, lastSpawnFailure ?: "mat-core daemon failed to start")

                try {
                    daemon.writer.write(jsonRequest)
                    daemon.writer.newLine()
                    daemon.writer.flush()
                } catch (e: Exception) {
                    val stderr = daemon.tailStderr()
                    destroyDaemon(daemon.gen)
                    val suffix = if (stderr.isNotEmpty()) " [stderr: $stderr]" else ""
                    return rpcErr(reqId, "IPC write error: ${e.message}$suffix")
                }

                val line = try {
                    daemon.stdoutQueue.poll(timeoutMs, TimeUnit.MILLISECONDS)
                } catch (_: InterruptedException) {
                    Thread.currentThread().interrupt()
                    destroyDaemon(daemon.gen)
                    return rpcErr(reqId, "IPC wait interrupted")
                }

                if (line == null) {
                    val stderr = daemon.tailStderr()
                    destroyDaemon(daemon.gen)
                    val suffix = if (stderr.isNotEmpty()) " [stderr: $stderr]" else ""
                    return rpcErr(reqId, "daemon timeout after ${timeoutMs}ms on $method$suffix")
                }
                if (line == DaemonInstance.EOF_SENTINEL) {
                    val stderr = daemon.tailStderr()
                    destroyDaemon(daemon.gen)
                    val suffix = if (stderr.isNotEmpty()) " [stderr: $stderr]" else ""
                    return rpcErr(reqId, "daemon EOF on stdout$suffix")
                }
                return line
            }
        }

        override fun isDaemonAlive(): Boolean {
            val d = currentDaemon ?: return false
            return isProcRunning(d.process)
        }
    }

    override fun onBind(intent: Intent): IBinder {
        return binder
    }

    override fun onUnbind(intent: Intent): Boolean {
        destroyDaemon(null)
        return false
    }

    override fun onDestroy() {
        destroyDaemon(null)
        super.onDestroy()
    }

    private fun isProcRunning(proc: Process): Boolean {
        return try {
            proc.exitValue()
            false
        } catch (_: IllegalThreadStateException) {
            true
        }
    }

    private fun waitForExit(proc: Process, timeoutMs: Long) {
        val deadline = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < deadline && isProcRunning(proc)) {
            try {
                Thread.sleep(50L)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
                return
            }
        }
    }

    private fun ensureDaemonRunning(): DaemonInstance? {
        synchronized(procLock) {
            val existing = currentDaemon
            if (existing != null && isProcRunning(existing.process)) {
                return existing
            }
            if (existing != null) {
                destroyDaemonLocked(existing.gen)
            }
            val now = System.currentTimeMillis()
            if (now < nextAllowedSpawnAtMs) {
                val waitSec = ((nextAllowedSpawnAtMs - now) + 999) / 1000
                lastSpawnFailure = "daemon respawn backoff (${waitSec}s remaining)"
                return null
            }
            return startDaemonLocked()
        }
    }

    private fun startDaemonLocked(): DaemonInstance? {
        val daemonBin = "${applicationInfo.nativeLibraryDir}/libmat_core.so"
        val binFile = File(daemonBin)
        if (!binFile.exists()) {
            recordSpawnFailure("missing native binary: $daemonBin")
            return null
        }

        return try {
            val pb = ProcessBuilder(daemonBin, "daemon")
            pb.directory(cacheDir)
            val proc = pb.start()
            val gen = genCounter.getAndIncrement()
            val writer = BufferedWriter(OutputStreamWriter(proc.outputStream, Charsets.UTF_8))
            val queue = LinkedBlockingQueue<String>()
            val stderrTail = ArrayDeque<String>(20)
            val instance = DaemonInstance(gen, proc, writer, queue, stderrTail)

            Thread({
                try {
                    BufferedReader(InputStreamReader(proc.inputStream, Charsets.UTF_8)).use { r ->
                        while (true) {
                            val line = r.readLine() ?: break
                            queue.offer(line)
                        }
                    }
                } catch (_: Exception) {
                } finally {
                    queue.offer(DaemonInstance.EOF_SENTINEL)
                }
            }, "mat-stdout-$gen").apply {
                isDaemon = true
                start()
            }

            Thread({
                try {
                    BufferedReader(InputStreamReader(proc.errorStream, Charsets.UTF_8)).use { r ->
                        while (true) {
                            val line = r.readLine() ?: break
                            synchronized(stderrTail) {
                                if (stderrTail.size >= 20) stderrTail.removeFirst()
                                stderrTail.addLast(line)
                            }
                        }
                    }
                } catch (_: Exception) {
                }
            }, "mat-stderr-$gen").apply {
                isDaemon = true
                start()
            }

            currentDaemon = instance
            consecutiveSpawnFailures = 0
            nextAllowedSpawnAtMs = 0L
            lastSpawnFailure = null
            instance
        } catch (e: Exception) {
            recordSpawnFailure("failed to spawn $daemonBin: ${e.message}")
            null
        }
    }

    private fun recordSpawnFailure(msg: String) {
        lastSpawnFailure = msg
        consecutiveSpawnFailures = (consecutiveSpawnFailures + 1).coerceAtMost(5)
        val backoffMs = (500L shl (consecutiveSpawnFailures - 1)).coerceAtMost(5_000L)
        nextAllowedSpawnAtMs = System.currentTimeMillis() + backoffMs
    }

    private fun destroyDaemon(expectedGen: Long?) {
        synchronized(procLock) {
            destroyDaemonLocked(expectedGen)
        }
    }

    private fun destroyDaemonLocked(expectedGen: Long?) {
        val d = currentDaemon ?: return
        if (expectedGen != null && d.gen != expectedGen) return
        currentDaemon = null
        try {
            d.writer.close()
        } catch (_: Exception) {
        }
        try {
            d.process.outputStream.close()
        } catch (_: Exception) {
        }
        try {
            d.process.inputStream.close()
        } catch (_: Exception) {
        }
        try {
            d.process.errorStream.close()
        } catch (_: Exception) {
        }
        d.process.destroy()
        waitForExit(d.process, 1_000L)
        if (isProcRunning(d.process)) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                d.process.destroyForcibly()
            } else {
                d.process.destroy()
            }
            waitForExit(d.process, 1_000L)
        }
        d.stdoutQueue.offer(DaemonInstance.EOF_SENTINEL)
    }

    private fun extractId(jsonRequest: String): Any {
        return try {
            val obj = JSONObject(jsonRequest)
            if (obj.has("id") && !obj.isNull("id")) obj.get("id") else JSONObject.NULL
        } catch (_: Exception) {
            JSONObject.NULL
        }
    }

    private fun extractMethod(jsonRequest: String): String {
        return try {
            JSONObject(jsonRequest).optString("method", "")
        } catch (_: Exception) {
            ""
        }
    }

    private fun rpcErr(id: Any, msg: String): String {
        return JSONObject().apply {
            put("jsonrpc", "2.0")
            put("id", id)
            put("error", JSONObject().apply {
                put("code", -32603)
                put("message", msg)
            })
        }.toString()
    }
}
