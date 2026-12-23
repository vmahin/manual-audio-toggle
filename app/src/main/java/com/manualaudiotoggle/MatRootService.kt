package com.manualaudiotoggle

import android.content.Context
import android.content.Intent
import android.os.IBinder
import com.topjohnwu.superuser.ipc.RootService
import org.json.JSONObject
import java.io.BufferedReader
import java.io.BufferedWriter
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * RootService implementation spawning `libmat_core.so daemon`.
 *
 * Runs as root in a separate process via libsu.
 */
class MatRootService : RootService() {

    private var process: Process? = null
    private var writer: BufferedWriter? = null
    private var reader: BufferedReader? = null
    private val nextId = AtomicInteger(1)
    private val lock = Any()

    override fun onBind(intent: Intent): IBinder? {
        ensureDaemonRunning()
        return object : IMatRootInterface.Stub() {
            override fun sendRpcRequest(jsonRequest: String): String {
                synchronized(lock) {
                    ensureDaemonRunning()
                    val p = process ?: return rpcErr(-1, "daemon process not running")
                    val w = writer ?: return rpcErr(-1, "writer null")
                    val r = reader ?: return rpcErr(-1, "reader null")

                    try {
                        w.write(jsonRequest)
                        w.newLine()
                        w.flush()

                        val line = r.readLine()
                            ?: return rpcErr(-1, "daemon EOF on stdout")
                        return line
                    } catch (e: Exception) {
                        destroyDaemon()
                        return rpcErr(-1, "IPC error: ${e.message}")
                    }
                }
            }

            override fun isDaemonAlive(): Boolean {
                synchronized(lock) {
                    val p = process ?: return false
                    return p.isAlive
                }
            }
        }
    }

    private fun ensureDaemonRunning() {
        synchronized(lock) {
            val p = process
            if (p != null && p.isAlive) {
                return
            }
            destroyDaemon()
            startDaemon()
        }
    }

    private fun startDaemon() {
        try {
            val nativeDir = applicationInfo.nativeLibraryDir
            val daemonBin = "$nativeDir/libmat_core.so"

            val pb = ProcessBuilder(daemonBin, "daemon")
            pb.directory(cacheDir)
            val proc = pb.start()
            this.process = proc

            this.writer = BufferedWriter(OutputStreamWriter(proc.outputStream, Charsets.UTF_8))
            this.reader = BufferedReader(InputStreamReader(proc.inputStream, Charsets.UTF_8))

            // Continuous stderr drain thread.
            Executors.newSingleThreadExecutor().submit {
                try {
                    val errReader = BufferedReader(InputStreamReader(proc.errorStream, Charsets.UTF_8))
                    var errLine: String?
                    while (errReader.readLine().also { errLine = it } != null) {
                        // Suppress or log stderr output.
                    }
                } catch (_: Exception) { }
            }
        } catch (e: Exception) {
            this.process = null
            this.writer = null
            this.reader = null
        }
    }

    private fun destroyDaemon() {
        synchronized(lock) {
            try {
                writer?.close()
            } catch (_: Exception) { }
            try {
                reader?.close()
            } catch (_: Exception) { }
            val p = process
            if (p != null) {
                p.destroy()
                try {
                    p.waitFor(1, TimeUnit.SECONDS)
                } catch (_: Exception) { }
                if (p.isAlive) {
                    p.destroyForcibly()
                }
            }
            process = null
            writer = null
            reader = null
        }
    }

    private fun rpcErr(id: Int, msg: String): String {
        val obj = JSONObject()
        obj.put("jsonrpc", "2.0")
        obj.put("id", id)
        val err = JSONObject()
        err.put("code", -32603)
        err.put("message", msg)
        obj.put("error", err)
        return obj.toString()
    }

    override fun onDestroy() {
        destroyDaemon()
        super.onDestroy()
    }
}
