package com.manualaudiotoggle

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import com.topjohnwu.superuser.Shell
import com.topjohnwu.superuser.ipc.RootService
import org.json.JSONObject
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * State and RPC manager for Manual Audio Toggle.
 */
class MatRepository private constructor(private val context: Context) {

    companion object {
        @Volatile
        private var instance: MatRepository? = null

        fun getInstance(context: Context): MatRepository {
            return instance ?: synchronized(this) {
                instance ?: MatRepository(context.applicationContext).also { instance = it }
            }
        }
    }

    private var rootInterface: IMatRootInterface? = null
    private var isBinding = false
    private val nextReqId = AtomicInteger(1)

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            rootInterface = IMatRootInterface.Stub.asInterface(service)
            isBinding = false
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            rootInterface = null
            isBinding = false
        }
    }

    fun bindRootService(onComplete: (Boolean) -> Unit) {
        if (rootInterface != null) {
            onComplete(true)
            return
        }
        if (!Shell.getShell().isRoot) {
            onComplete(false)
            return
        }

        val intent = Intent(context, MatRootService::class.java)
        RootService.bind(intent, connection)

        // Bounded wait for service connection.
        Thread {
            var count = 0
            while (rootInterface == null && count < 20) {
                Thread.sleep(100)
                count++
            }
            onComplete(rootInterface != null)
        }.start()
    }

    fun sendRpc(method: String, params: JSONObject? = null): JSONObject? {
        val iface = rootInterface ?: return null
        val id = nextReqId.getAndIncrement()

        val req = JSONObject()
        req.put("jsonrpc", "2.0")
        req.put("id", id)
        req.put("method", method)
        if (params != null) {
            req.put("params", params)
        }

        return try {
            val respStr = iface.sendRpcRequest(req.toString())
            JSONObject(respStr)
        } catch (_: Exception) {
            null
        }
    }

    fun getLiveState(): String {
        val resp = sendRpc("get_state") ?: return "Unknown"
        val res = resp.optJSONObject("result") ?: return "Unknown"
        return res.optString("live", "Unknown")
    }

    fun setState(label: String): Boolean {
        val params = JSONObject()
        params.put("state", label)
        val resp = sendRpc("set_state", params) ?: return false
        val res = resp.optJSONObject("result") ?: return false
        return res.optBoolean("ok", false)
    }

    fun restartAudioserver(): JSONObject? {
        val resp = sendRpc("restart_audioserver") ?: return null
        return resp.optJSONObject("result")
    }

    fun getBootHookScripts(): JSONObject? {
        val resp = sendRpc("boot_hook_scripts") ?: return null
        return resp.optJSONObject("result")
    }

    fun getLogs(): List<String> {
        val resp = sendRpc("logs") ?: return emptyList()
        val res = resp.optJSONObject("result") ?: return emptyList()
        val arr = res.optJSONArray("logs") ?: return emptyList()
        val list = mutableListOf<String>()
        for (i in 0 until arr.length()) {
            list.add(arr.getString(i))
        }
        return list
    }
}
