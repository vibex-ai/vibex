package ai.vibex.mobile.vscreen.priv

import ai.vibex.mobile.vscreen.IVScreenPrivileged
import android.content.ComponentName
import android.content.Context
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.Build
import android.os.IBinder
import android.util.Log
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import rikka.shizuku.Shizuku
import java.io.BufferedReader
import java.io.InputStreamReader
import java.util.concurrent.atomic.AtomicReference

/**
 * Privilege channel manager for Android virtual-screen control.
 *
 * MVP priority order:
 * 1. Shizuku (including API_V23 compatible forks such as Sui / AXManager / Shevery)
 *    via [Shizuku.bindUserService] running [VScreenPrivilegedService] at uid=2000.
 * 2. Root fallback (`su 2000` preferred, `su 0` fallback) for command-level privilege
 *    when Shizuku is not installed or stopped.
 */
object PrivilegeBridge {
    private const val TAG = "VibexVScreenPriv"
    private const val SHIZUKU_PERMISSION_REQ_CODE = 0x5642
    private const val USER_SERVICE_SUFFIX = "vscreen_priv"

    private val boundService = AtomicReference<IVScreenPrivileged?>(null)
    private var pendingBind: CompletableDeferred<IVScreenPrivileged?>? = null
    private var userServiceArgs: Shizuku.UserServiceArgs? = null
    @Volatile
    private var rootAvailableCache: Boolean? = null

    private val serviceConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            val iface = if (service != null && service.pingBinder()) {
                IVScreenPrivileged.Stub.asInterface(service)
            } else {
                null
            }
            boundService.set(iface)
            pendingBind?.complete(iface)
            pendingBind = null
            Log.i(TAG, "Privileged UserService connected: ${iface != null}")
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            boundService.set(null)
            Log.w(TAG, "Privileged UserService disconnected")
        }
    }

    fun isApiSupported(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R

    fun isShizukuBinderAlive(): Boolean = try {
        Shizuku.pingBinder()
    } catch (_: Throwable) {
        false
    }

    fun isShizukuGranted(): Boolean {
        if (!isShizukuBinderAlive()) return false
        return try {
            if (Shizuku.isPreV11()) {
                false
            } else {
                Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED
            }
        } catch (_: Throwable) {
            false
        }
    }

    fun requestShizukuPermission(): Boolean {
        if (!isShizukuBinderAlive()) return false
        return try {
            if (!isShizukuGranted()) {
                Shizuku.requestPermission(SHIZUKU_PERMISSION_REQ_CODE)
            }
            true
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to request Shizuku permission", t)
            false
        }
    }

    fun isRootAvailable(forceRefresh: Boolean = false): Boolean {
        if (!forceRefresh) {
            rootAvailableCache?.let { return it }
        }
        val ok = runSuCommand("id -u") != null
        rootAvailableCache = ok
        return ok
    }

    /**
     * Returns `"shizuku"`, `"root"`, or `"none"`.
     */
    fun activeMode(): String = when {
        isShizukuGranted() -> "shizuku"
        isRootAvailable() -> "root"
        else -> "none"
    }

    fun isReady(): Boolean = isApiSupported() && activeMode() != "none"

    /**
     * Returns the bound Shizuku [IVScreenPrivileged] service, binding on demand.
     */
    suspend fun ensureBound(context: Context): IVScreenPrivileged? {
        boundService.get()?.let { existing ->
            if (existing.asBinder().pingBinder()) return existing
            boundService.set(null)
        }
        if (!isShizukuGranted()) return null

        val deferred = synchronized(this) {
            boundService.get()?.let { if (it.asBinder().pingBinder()) return it }
            val existingDeferred = pendingBind
            if (existingDeferred != null && !existingDeferred.isCompleted) {
                existingDeferred
            } else {
                val created = CompletableDeferred<IVScreenPrivileged?>()
                pendingBind = created
                val args = Shizuku.UserServiceArgs(
                    ComponentName(context.packageName, VScreenPrivilegedService::class.java.name)
                )
                    .daemon(false)
                    .processNameSuffix(USER_SERVICE_SUFFIX)
                    .debuggable(false)
                    .version(1)
                userServiceArgs = args
                try {
                    Shizuku.bindUserService(args, serviceConnection)
                } catch (t: Throwable) {
                    Log.e(TAG, "Shizuku.bindUserService failed", t)
                    pendingBind = null
                    created.complete(null)
                }
                created
            }
        }
        return withTimeoutOrNull(8_000L) { deferred.await() }
    }

    fun currentService(): IVScreenPrivileged? {
        val svc = boundService.get() ?: return null
        return if (svc.asBinder().pingBinder()) svc else {
            boundService.set(null)
            null
        }
    }

    fun unbind() {
        val args = userServiceArgs ?: return
        try {
            Shizuku.unbindUserService(args, serviceConnection, true)
        } catch (t: Throwable) {
            Log.w(TAG, "unbindUserService failed", t)
        } finally {
            boundService.set(null)
            userServiceArgs = null
        }
    }

    /**
     * Executes a shell command via `su 2000` (shell UID) first, falling back to `su 0`.
     */
    fun runSuCommand(command: String): String? {
        val attempts = listOf(
            arrayOf("su", "2000", "-c", command),
            arrayOf("su", "-c", command),
        )
        for (argv in attempts) {
            try {
                val proc = ProcessBuilder(*argv).redirectErrorStream(true).start()
                val output = BufferedReader(InputStreamReader(proc.inputStream)).use { it.readText() }
                val code = proc.waitFor()
                if (code == 0) {
                    return output.trim()
                }
            } catch (_: Throwable) {
                // Try next su form.
            }
        }
        return null
    }

    suspend fun runSuCommandAsync(command: String): String? = withContext(Dispatchers.IO) {
        runSuCommand(command)
    }
}
