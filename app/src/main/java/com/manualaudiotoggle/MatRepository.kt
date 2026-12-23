package com.manualaudiotoggle

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import com.topjohnwu.superuser.Shell
import com.topjohnwu.superuser.ipc.RootService
import org.json.JSONObject
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

data class DiagnosticsData(
    val connected: Boolean = false,
    val rootDenied: Boolean = false,
    val errorMessage: String? = null,
    val rootManager: String = "Unknown",
    val resetpropPath: String = "Not found",
    val selinuxMode: String = "Unknown",
    val audioserverPid: Int? = null,
    val audioserverUptimeSec: Long? = null,
    val daemonUid: Int? = null,
    val daemonPid: Int? = null,
    val bootHookStatus: String = "Unknown",
    val bootHookIssues: List<String> = emptyList(),
    val desiredState: String = "Unknown",
    val liveState: String = "Unknown",
    val rawProp: String? = null,
    val inSync: Boolean = false,
    val recoveryFlag: Boolean = false,
    val consecutiveRestartFails: Int = 0,
    val lastLatencyMs: Long = 0L
)

data class ActionResult(
    val ok: Boolean,
    val message: String,
    val oldPid: Int? = null,
    val newPid: Int? = null,
    val latencyMs: Long? = null
)

class MatRepository private constructor(private val appContext: Context) {

    companion object {
        @Volatile
        private var instance: MatRepository? = null

        fun getInstance(context: Context): MatRepository {
            return instance ?: synchronized(this) {
                instance ?: MatRepository(context.applicationContext).also { instance = it }
            }
        }
    }

    private val mainHandler = Handler(Looper.getMainLooper())
    private val ioExecutor = Executors.newSingleThreadExecutor { r ->
        Thread(r, "mat-repo-io").apply { isDaemon = true }
    }
    private val bindLock = Any()
    private val nextReqId = AtomicInteger(1)

    @Volatile
    private var rootInterface: IMatRootInterface? = null

    @Volatile
    private var activeLatch: CountDownLatch? = null

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            rootInterface = IMatRootInterface.Stub.asInterface(service)
            synchronized(bindLock) {
                activeLatch?.countDown()
            }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            rootInterface = null
            synchronized(bindLock) {
                activeLatch?.countDown()
            }
        }

        override fun onBindingDied(name: ComponentName?) {
            rootInterface = null
            synchronized(bindLock) {
                activeLatch?.countDown()
            }
        }

        override fun onNullBinding(name: ComponentName?) {
            rootInterface = null
            synchronized(bindLock) {
                activeLatch?.countDown()
            }
        }
    }

    private fun ensureConnectedBlocking(): Pair<Boolean, String?> {
        val current = rootInterface
        if (current != null) {
            return Pair(true, null)
        }

        val isRoot = try {
            Shell.getCachedShell()?.let { cached ->
                if (!cached.isRoot) {
                    try { cached.close() } catch (_: Exception) {}
                }
            }
            Shell.getShell().isRoot
        } catch (e: Exception) {
            return Pair(false, "Root check error: ${e.message}")
        }

        if (!isRoot) {
            return Pair(false, "Root access denied or unavailable (Magisk / KernelSU / APatch required)")
        }

        val latch: CountDownLatch
        val shouldInitiateBind: Boolean
        synchronized(bindLock) {
            if (rootInterface != null) {
                return Pair(true, null)
            }
            val existing = activeLatch
            if (existing != null && existing.count > 0) {
                latch = existing
                shouldInitiateBind = false
            } else {
                latch = CountDownLatch(1)
                activeLatch = latch
                shouldInitiateBind = true
            }
        }

        if (shouldInitiateBind) {
            val intent = Intent(appContext, MatRootService::class.java)
            mainHandler.post {
                try {
                    RootService.bind(intent, connection)
                } catch (_: Exception) {
                    rootInterface = null
                    synchronized(bindLock) {
                        activeLatch?.countDown()
                    }
                }
            }
        }

        val signaled = try {
            latch.await(10, TimeUnit.SECONDS)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
            false
        }

        synchronized(bindLock) {
            if (activeLatch === latch) activeLatch = null
        }

        return if (signaled && rootInterface != null) {
            Pair(true, null)
        } else {
            Pair(false, "Timed out binding libsu RootService")
        }
    }

    private fun sendRpcBlocking(method: String, params: JSONObject? = null): Pair<JSONObject?, String?> {
        val (ok, bindErr) = ensureConnectedBlocking()
        if (!ok) return Pair(null, bindErr ?: "Not connected")

        val iface = rootInterface ?: return Pair(null, "RootService disconnected")
        val id = nextReqId.getAndIncrement()
        val req = JSONObject().apply {
            put("jsonrpc", "2.0")
            put("id", id)
            put("method", method)
            if (params != null) put("params", params)
        }

        return try {
            val respStr = iface.sendRpcRequest(req.toString())
            val obj = JSONObject(respStr)
            if (obj.has("error") && !obj.isNull("error")) {
                val errMsg = obj.optJSONObject("error")?.optString("message", "RPC error") ?: "RPC error"
                Pair(null, errMsg)
            } else {
                Pair(obj.optJSONObject("result"), null)
            }
        } catch (e: Exception) {
            rootInterface = null
            Pair(null, "Binder IPC failed: ${e.message}")
        }
    }

    private fun fetchDiagnosticsBlocking(): DiagnosticsData {
        val (res, err) = sendRpcBlocking("get_diagnostics")
        if (res == null) {
            val denied = err?.contains("Root access denied", ignoreCase = true) == true
            return DiagnosticsData(
                connected = false,
                rootDenied = denied,
                errorMessage = err ?: "Failed to read diagnostics"
            )
        }
        val uid = if (res.has("daemon_uid") && !res.isNull("daemon_uid")) res.optInt("daemon_uid") else null
        val uidError = if (uid != null && uid != 0) "Warning: daemon UID is $uid (expected 0/root)" else null
        val issuesArr = res.optJSONArray("boot_hook_issues")
        val issues = mutableListOf<String>()
        if (issuesArr != null) {
            for (i in 0 until issuesArr.length()) {
                issues.add(issuesArr.optString(i))
            }
        }
        val rp = if (res.has("resetprop") && !res.isNull("resetprop")) res.optString("resetprop") else "Not found"
        val asPid = if (res.has("audioserver_pid") && !res.isNull("audioserver_pid")) res.optInt("audioserver_pid") else null
        val asUp = if (res.has("audioserver_uptime_sec") && !res.isNull("audioserver_uptime_sec")) res.optLong("audioserver_uptime_sec") else null
        val rawProp = if (res.has("raw_prop") && !res.isNull("raw_prop")) res.optString("raw_prop") else null
        return DiagnosticsData(
            connected = true,
            rootDenied = false,
            errorMessage = uidError,
            rootManager = res.optString("root_manager", "Unknown"),
            resetpropPath = rp,
            selinuxMode = res.optString("selinux", "Unknown"),
            audioserverPid = asPid,
            audioserverUptimeSec = asUp,
            daemonUid = uid,
            daemonPid = if (res.has("daemon_pid") && !res.isNull("daemon_pid")) res.optInt("daemon_pid") else null,
            bootHookStatus = res.optString("boot_hook_status", "Unknown"),
            bootHookIssues = issues,
            desiredState = res.optString("desired", "Unknown"),
            liveState = res.optString("live", "Unknown"),
            rawProp = rawProp,
            inSync = res.optBoolean("in_sync", false),
            recoveryFlag = res.optBoolean("recovery_flag", false),
            consecutiveRestartFails = res.optInt("consecutive_restart_fails", 0),
            lastLatencyMs = res.optLong("last_latency_ms", 0L)
        )
    }

    fun loadDiagnostics(onComplete: (DiagnosticsData) -> Unit) {
        ioExecutor.execute {
            val diag = fetchDiagnosticsBlocking()
            mainHandler.post { onComplete(diag) }
        }
    }

    fun setState(label: String, restart: Boolean = true, onComplete: (ActionResult, DiagnosticsData) -> Unit) {
        ioExecutor.execute {
            val params = JSONObject().apply {
                put("state", label)
                put("restart", restart)
            }
            val (res, err) = sendRpcBlocking("set_state", params)
            val action = if (res == null) {
                ActionResult(false, err ?: "Failed to set state")
            } else {
                val ok = res.optBoolean("ok", false)
                val rep = res.optJSONObject("restart")
                val oldPid = if (rep != null && !rep.isNull("old_pid")) rep.optInt("old_pid") else null
                val newPid = if (rep != null && !rep.isNull("new_pid")) rep.optInt("new_pid") else null
                val lat = if (rep != null && !rep.isNull("latency_ms")) rep.optLong("latency_ms") else null
                val resErr = if (res.has("error") && !res.isNull("error")) res.optString("error") else null
                val msg = if (ok) {
                    val pidPart = if (oldPid != null && newPid != null) " • PID $oldPid → $newPid" else ""
                    val latPart = if (lat != null) " • ${lat}ms" else ""
                    "Applied ${res.optString("live", label)}$pidPart$latPart"
                } else {
                    resErr ?: "Apply failed"
                }
                ActionResult(ok, msg, oldPid, newPid, lat)
            }
            val diag = fetchDiagnosticsBlocking()
            mainHandler.post { onComplete(action, diag) }
        }
    }

    fun recoverStock(onComplete: (ActionResult, DiagnosticsData) -> Unit) {
        ioExecutor.execute {
            val (res, err) = sendRpcBlocking("recover_stock")
            val action = if (res == null) {
                ActionResult(false, err ?: "Recovery failed")
            } else {
                val ok = res.optBoolean("ok", false)
                val rep = res.optJSONObject("restart")
                val lat = if (rep != null && !rep.isNull("latency_ms")) rep.optLong("latency_ms") else null
                val resErr = if (res.has("error") && !res.isNull("error")) res.optString("error") else null
                ActionResult(
                    ok,
                    if (ok) "Stock Default restored & audio recovered (${lat ?: 0}ms)" else (resErr ?: "Recovery error")
                )
            }
            val diag = fetchDiagnosticsBlocking()
            mainHandler.post { onComplete(action, diag) }
        }
    }

    fun runSimpleAction(method: String, onComplete: (ActionResult, DiagnosticsData) -> Unit) {
        ioExecutor.execute {
            val (res, err) = sendRpcBlocking(method)
            val action = if (res == null) {
                ActionResult(false, err ?: "$method failed")
            } else {
                val ok = res.optBoolean("ok", false)
                val resErr = if (res.has("error") && !res.isNull("error")) res.optString("error") else null
                val msg = res.optString("message", "").ifBlank {
                    resErr ?: res.optString("status", if (ok) "Done" else "Failed")
                }
                ActionResult(ok, msg)
            }
            val diag = fetchDiagnosticsBlocking()
            mainHandler.post { onComplete(action, diag) }
        }
    }

    fun fetchLogs(onComplete: (List<String>) -> Unit) {
        ioExecutor.execute {
            val (res, _) = sendRpcBlocking("logs")
            val arr = res?.optJSONArray("logs")
            val out = mutableListOf<String>()
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    out.add(arr.optString(i))
                }
            }
            mainHandler.post { onComplete(out) }
        }
    }

    fun disconnect() {
        mainHandler.post {
            try {
                RootService.unbind(connection)
            } catch (_: Exception) {
            }
            rootInterface = null
        }
    }
}
