package ai.vibex.mobile.vscreen.priv

import android.annotation.SuppressLint
import android.content.AttributionSource
import android.content.Context
import android.net.Uri
import android.os.Binder
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.os.Looper
import android.os.Process
import android.util.Log
import org.lsposed.hiddenapibypass.HiddenApiBypass
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.io.PrintWriter
import java.io.StringWriter
import java.net.InetAddress
import java.net.ServerSocket
import java.security.MessageDigest
import kotlin.concurrent.thread

/**
 * Standalone `app_process` entry point launched at `uid=2000` (shell) via Vibex's
 * built-in Wireless ADB client or `su 2000`.
 *
 * Hosts [VScreenPrivilegedService], delivers its [IBinder] to [VScreenBinderProvider],
 * and keeps a secret-authenticated loopback control socket so Vibex can seamlessly
 * re-attach after an app restart without re-enabling Wireless Debugging.
 */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi")
object VScreenShellMain {
    private const val TAG = "VibexShellMain"
    const val BOOTSTRAP_CFG_PATH = "/data/local/tmp/vibex_vscreen_bootstrap.cfg"
    const val PORT_FILE_PATH = "/data/local/tmp/vibex_vscreen_svc.port"
    const val PID_FILE_PATH = "/data/local/tmp/vibex_vscreen_svc.pid"
    const val LOG_FILE_PATH = "/data/local/tmp/vibex_vscreen_svc.log"
    const val PREV_LOG_FILE_PATH = "/data/local/tmp/vibex_vscreen_svc.log.prev"

    @JvmStatic
    fun main(args: Array<String>) {
        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            noteThrowable("uncaught exception on thread=${thread.name} pid=${Process.myPid()}", throwable)
            kotlin.system.exitProcess(10)
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            try {
                HiddenApiBypass.addHiddenApiExemptions("")
            } catch (t: Throwable) {
                Log.w(TAG, "HiddenApiBypass init warning: ${t.message}")
            }
        }

        val targetPackage = args.getOrNull(0)?.trim().takeUnless { it.isNullOrEmpty() }
            ?: "ai.vibex.mobile"

        // Read single-use token and daemon secret from stdin (preferred, never exposed in /proc cmdline),
        // with args fallback for diagnostic CLI runs.
        val (initialToken, daemonSecret) = readCredentials(args)
        try {
            File(BOOTSTRAP_CFG_PATH).delete()
        } catch (_: Throwable) {
        }
        if (initialToken.isBlank() || daemonSecret.isBlank()) {
            Log.e(TAG, "Missing bootstrap token or daemon secret; exiting")
            System.exit(2)
        }

        if (Looper.getMainLooper() == null) {
            @Suppress("DEPRECATION")
            Looper.prepareMainLooper()
        }

        val shellContext = createShellContext() ?: run {
            Log.e(TAG, "Failed to initialize shell Context in app_process; exiting")
            kotlin.system.exitProcess(3)
        }

        // Write PID file so future launches can inspect/replace stale instances cleanly.
        try {
            File(PID_FILE_PATH).writeText("${Process.myPid()}\n")
            File(PID_FILE_PATH).setReadable(true, false)
        } catch (_: Throwable) {
        }

        val service = VScreenPrivilegedService(shellContext)
        val binder = service.asBinder()

        val serverSocket = ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))
        val localPort = serverSocket.localPort
        try {
            val pf = File(PORT_FILE_PATH)
            pf.writeText("$localPort\n")
            pf.setReadable(true, false)
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to write port file: ${t.message}")
        }

        // Start loopback rebind server so restarted Vibex app processes can re-acquire this Binder
        // without needing Wireless Debugging turned on again.
        thread(isDaemon = true, name = "vibex-shell-rebind") {
            runRebindLoop(serverSocket, shellContext, targetPackage, binder, daemonSecret, localPort)
        }

        // VScreenPrivilegedService already grants WRITE_SECURE_SETTINGS for the default
        // package; only issue a separate grant when invoked for a custom target package.
        if (targetPackage != "ai.vibex.mobile") {
            thread(isDaemon = true, name = "vibex-shell-perms") {
                grantWriteSecureSettings(targetPackage)
            }
        }

        var delivered = deliverBinderToApp(shellContext, targetPackage, binder, initialToken, localPort)
        note("ready uid=${Process.myUid()} pid=${Process.myPid()} port=$localPort delivered=$delivered")
        if (!delivered) {
            // Retry briefly in case the app's ContentProvider was still warming up.
            for (attempt in 1..5) {
                Thread.sleep(300L)
                if (deliverBinderToApp(shellContext, targetPackage, binder, initialToken, localPort)) {
                    delivered = true
                    break
                }
            }
        }
        if (!delivered) {
            // The Binder could not be handed over, but the daemon itself is
            // healthy and reachable on its loopback port. Exiting here is what
            // turned a recoverable hand-off miss into "the service never
            // started": the app can still rebind with the persisted secret, and
            // the port file tells it where. Stay up and let it try.
            note("could not deliver Binder to $targetPackage; staying up for loopback rebind on port $localPort")
        }

        try {
            Looper.loop()
            note("Looper.loop exited normally pid=${Process.myPid()}")
        } catch (t: Throwable) {
            noteThrowable("Looper.loop threw pid=${Process.myPid()}", t)
            kotlin.system.exitProcess(11)
        }
    }

    private fun grantWriteSecureSettings(targetPackage: String) {
        try {
            val proc = ProcessBuilder(
                "pm",
                "grant",
                targetPackage,
                "android.permission.WRITE_SECURE_SETTINGS",
            ).redirectErrorStream(true).start()
            val out = BufferedReader(InputStreamReader(proc.inputStream)).use { it.readText().trim() }
            val code = proc.waitFor()
            if (code == 0) {
                Log.i(TAG, "Granted WRITE_SECURE_SETTINGS to $targetPackage")
            } else {
                Log.w(TAG, "pm grant WRITE_SECURE_SETTINGS exited with $code: $out")
            }
        } catch (t: Throwable) {
            Log.w(TAG, "pm grant WRITE_SECURE_SETTINGS skipped: ${t.message}")
        }
    }

    /**
     * Records a line in the bootstrap log the app reads back on failure.
     *
     * `Log.*` output only reaches logcat, which a release build's user cannot
     * see; without this the app reported a bare timeout with no reason.
     */
    private fun note(message: String) {
        Log.i(TAG, message)
        try {
            File(LOG_FILE_PATH).appendText("$message\n")
        } catch (_: Throwable) {
        }
    }

    private fun noteThrowable(prefix: String, t: Throwable) {
        Log.e(TAG, prefix, t)
        try {
            val sw = StringWriter()
            t.printStackTrace(PrintWriter(sw))
            File(LOG_FILE_PATH).appendText("$prefix: ${t.javaClass.name}: ${t.message}\n$sw\n")
        } catch (_: Throwable) {
        }
    }

    private fun readCredentials(args: Array<String>): Pair<String, String> {
        var token = args.getOrNull(1)?.trim().orEmpty()
        var secret = args.getOrNull(2)?.trim().orEmpty()
        if (token.isNotEmpty() && secret.isNotEmpty()) {
            return token to secret
        }
        try {
            val reader = BufferedReader(InputStreamReader(System.`in`))
            val line1 = reader.readLine()?.trim().orEmpty()
            val line2 = reader.readLine()?.trim().orEmpty()
            if (line1.isNotEmpty()) token = line1
            if (line2.isNotEmpty()) secret = line2
        } catch (_: Throwable) {
        }
        return token to secret
    }

    private fun createShellContext(): Context? {
        return try {
            val atClass = Class.forName("android.app.ActivityThread")
            val activityThread = atClass.getMethod("systemMain").invoke(null) ?: return null
            val systemCtx = atClass.getMethod("getSystemContext").invoke(activityThread) as? Context
                ?: return null
            val baseCtx = try {
                systemCtx.createPackageContext(
                    "com.android.shell",
                    Context.CONTEXT_IGNORE_SECURITY,
                )
            } catch (t: Throwable) {
                Log.w(TAG, "createPackageContext(com.android.shell) failed, using systemContext: ${t.message}")
                systemCtx
            }
            patchShellOpPackage(baseCtx)
            object : android.content.ContextWrapper(baseCtx) {
                override fun getPackageName(): String = "com.android.shell"
                override fun getOpPackageName(): String = "com.android.shell"
                override fun getAttributionSource(): AttributionSource {
                    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        AttributionSource.Builder(Process.myUid())
                            .setPackageName("com.android.shell")
                            .build()
                    } else {
                        super.getAttributionSource()
                    }
                }
            }
        } catch (t: Throwable) {
            Log.e(TAG, "ActivityThread.systemMain failed", t)
            null
        }
    }

    private fun patchShellOpPackage(ctx: Context) {
        try {
            var cls: Class<*>? = ctx.javaClass
            while (cls != null && cls != Any::class.java) {
                for (fieldName in listOf("mOpPackageName", "mBasePackageName")) {
                    try {
                        val f = cls.getDeclaredField(fieldName)
                        f.isAccessible = true
                        f.set(ctx, "com.android.shell")
                    } catch (_: NoSuchFieldException) {
                    }
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    try {
                        val f = cls.getDeclaredField("mAttributionSource")
                        f.isAccessible = true
                        val attr = AttributionSource.Builder(Process.myUid())
                            .setPackageName("com.android.shell")
                            .build()
                        f.set(ctx, attr)
                    } catch (_: NoSuchFieldException) {
                    }
                }
                cls = cls.superclass
            }
        } catch (t: Throwable) {
            Log.w(TAG, "patchShellOpPackage warning: ${t.message}")
        }
    }

    private fun runRebindLoop(
        serverSocket: ServerSocket,
        shellContext: Context,
        targetPackage: String,
        binder: IBinder,
        daemonSecret: String,
        localPort: Int,
    ) {
        val expectedSecretBytes = daemonSecret.toByteArray(Charsets.UTF_8)
        while (!serverSocket.isClosed) {
            val client = try {
                serverSocket.accept()
            } catch (_: Throwable) {
                break
            }
            try {
                client.soTimeout = 3_000
                val reader = BufferedReader(InputStreamReader(client.getInputStream()))
                val writer = OutputStreamWriter(client.getOutputStream())
                val line = reader.readLine()?.trim().orEmpty()
                val parts = line.split(' ')
                when (parts.firstOrNull()) {
                    "PING" -> {
                        val provided = parts.getOrNull(1)?.toByteArray(Charsets.UTF_8) ?: ByteArray(0)
                        if (MessageDigest.isEqual(expectedSecretBytes, provided)) {
                            writer.write("PONG\n")
                        } else {
                            writer.write("DENIED\n")
                        }
                        writer.flush()
                    }

                    "REBIND" -> {
                        val provided = parts.getOrNull(1)?.toByteArray(Charsets.UTF_8) ?: ByteArray(0)
                        val newToken = parts.getOrNull(2).orEmpty()
                        if (newToken.isNotBlank() && MessageDigest.isEqual(expectedSecretBytes, provided)) {
                            val ok = deliverBinderToApp(shellContext, targetPackage, binder, newToken, localPort)
                            writer.write(if (ok) "OK\n" else "FAIL\n")
                        } else {
                            writer.write("DENIED\n")
                        }
                        writer.flush()
                    }

                    "STOP" -> {
                        val provided = parts.getOrNull(1)?.toByteArray(Charsets.UTF_8) ?: ByteArray(0)
                        if (MessageDigest.isEqual(expectedSecretBytes, provided)) {
                            writer.write("BYE\n")
                            writer.flush()
                            try {
                                client.close()
                                serverSocket.close()
                            } catch (_: Throwable) {
                            }
                            System.exit(0)
                        } else {
                            writer.write("DENIED\n")
                            writer.flush()
                        }
                    }

                    else -> {
                        writer.write("ERR\n")
                        writer.flush()
                    }
                }
            } catch (_: Throwable) {
            } finally {
                try {
                    client.close()
                } catch (_: Throwable) {
                }
            }
        }
    }

    private fun deliverBinderToApp(
        shellContext: Context,
        targetPackage: String,
        binder: IBinder,
        token: String,
        localPort: Int,
    ): Boolean {
        val authority = "$targetPackage.vscreen.binder"
        val extras = Bundle().apply {
            putString(VScreenBinderProvider.EXTRA_TOKEN, token)
            putBinder(VScreenBinderProvider.EXTRA_BINDER, binder)
            putInt(VScreenBinderProvider.EXTRA_PORT, localPort)
        }

        // Primary path for standalone app_process: IActivityManager.getContentProviderExternal
        val deliveredByAm = deliverViaActivityManager(authority, extras)
        if (deliveredByAm) {
            return true
        }
        Log.w(TAG, "ActivityManager provider handoff did not deliver; trying ContentResolver")

        // Fallback path: direct ContentResolver.call via shellContext
        return try {
            val res = shellContext.contentResolver.call(
                Uri.parse("content://$authority"),
                VScreenBinderProvider.METHOD_REGISTER_BINDER,
                null,
                extras,
            )
            res?.getBoolean("ok", false) == true
        } catch (t: Throwable) {
            Log.w(TAG, "contentResolver.call fallback failed: ${t.message}")
            false
        }
    }

    private fun deliverViaActivityManager(authority: String, extras: Bundle): Boolean {
        val tokenBinder = Binder()
        var amService: Any? = null
        try {
            val amClass = Class.forName("android.app.ActivityManager")
            amService = amClass.getMethod("getService").invoke(null)
            if (amService == null) {
                Log.w(TAG, "ActivityManager.getService() returned null")
                return false
            }
            val getProvider = amService.javaClass.getMethod(
                "getContentProviderExternal",
                String::class.java,
                Int::class.javaPrimitiveType,
                IBinder::class.java,
                String::class.java,
            )
            val holder = getProvider.invoke(amService, authority, 0, tokenBinder, "*cmd*")
            if (holder == null) {
                Log.w(TAG, "getContentProviderExternal($authority) returned no holder")
                return false
            }
            val providerField = holder.javaClass.getField("provider")
            val provider = providerField.get(holder)
            if (provider == null) {
                Log.w(TAG, "content provider holder for $authority carries no provider")
                return false
            }
            Log.i(TAG, "calling $authority through the provider obtained from ActivityManager")

            val result: Bundle? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                val attr = AttributionSource.Builder(Process.myUid())
                    .setPackageName("com.android.shell")
                    .build()
                val callMethod = provider.javaClass.getMethod(
                    "call",
                    AttributionSource::class.java,
                    String::class.java,
                    String::class.java,
                    String::class.java,
                    Bundle::class.java,
                )
                callMethod.invoke(
                    provider,
                    attr,
                    authority,
                    VScreenBinderProvider.METHOD_REGISTER_BINDER,
                    null,
                    extras,
                ) as? Bundle
            } else {
                val callMethod = provider.javaClass.getMethod(
                    "call",
                    String::class.java,
                    String::class.java,
                    String::class.java,
                    String::class.java,
                    String::class.java,
                    Bundle::class.java,
                )
                callMethod.invoke(
                    provider,
                    "com.android.shell",
                    null,
                    authority,
                    VScreenBinderProvider.METHOD_REGISTER_BINDER,
                    null,
                    extras,
                ) as? Bundle
            }
            return result?.getBoolean("ok", false) == true
        } catch (t: Throwable) {
            Log.e(TAG, "IActivityManager.getContentProviderExternal fallback failed", t)
            return false
        } finally {
            if (amService != null) {
                try {
                    val remove = amService.javaClass.getMethod(
                        "removeContentProviderExternalAsUser",
                        String::class.java,
                        IBinder::class.java,
                        Int::class.javaPrimitiveType,
                    )
                    remove.invoke(amService, authority, tokenBinder, 0)
                } catch (_: Throwable) {
                }
            }
        }
    }
}
