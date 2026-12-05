package ai.vibex.mobile.vscreen.priv

import ai.vibex.mobile.vscreen.IVScreenPrivileged
import ai.vibex.mobile.vscreen.adb.AdbAuthRequiredException
import ai.vibex.mobile.vscreen.adb.AdbKeyStore
import ai.vibex.mobile.vscreen.adb.AdbMdnsDiscovery
import ai.vibex.mobile.vscreen.adb.AdbTlsClient
import ai.vibex.mobile.vscreen.adb.WirelessAdbCoordinator
import ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher
import ai.vibex.mobile.vscreen.core.VScreenEngine
import android.content.ComponentName
import android.content.Context
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.Build
import android.os.IBinder
import android.util.Log
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import rikka.shizuku.Shizuku
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.InetSocketAddress
import java.net.Socket
import java.security.SecureRandom
import java.util.concurrent.atomic.AtomicReference

/**
 * Privilege channel manager for Android virtual-screen control.
 *
 * Priority order:
 * 1. Built-in shell daemon (`wireless_adb`) running [VScreenPrivilegedService] at
 *    `uid=2000` via `app_process`, bootstrapped over loopback rebind, local TCP ADB
 *    (`127.0.0.1:5555`, works without Wi-Fi), or Wireless Debugging TLS.
 * 2. Shizuku (`shizuku`) via [Shizuku.bindUserService].
 * 3. Root fallback (`root`, `su 2000` preferred, `su 0` fallback) bootstrapping
 *    [VScreenShellMain] or executing shell commands.
 */
object PrivilegeBridge {
    private const val TAG = "VibexVScreenPriv"
    private const val SHIZUKU_PERMISSION_REQ_CODE = 0x5642
    private const val USER_SERVICE_SUFFIX = "vscreen_priv"

    private val boundService = AtomicReference<IVScreenPrivileged?>(null)
    private val boundSource = AtomicReference("none")
    @Volatile
    private var lastAppContext: Context? = null
    private var pendingShizukuBind: CompletableDeferred<IVScreenPrivileged?>? = null
    private var userServiceArgs: Shizuku.UserServiceArgs? = null

    /**
     * Single-flight guard for shell daemon rebind/bootstrap paths so concurrent
     * RPCs and background recovery never race to `kill $(cat pidFile)` each other.
     */
    private val bootstrapMutex = Mutex()
    private val shellBindLock = Any()
    /**
     * Outstanding shell hand-offs, keyed by their single-use token.
     *
     * More than one can be in flight at once — a port probe, the Wireless ADB
     * bootstrap, and a status refresh all ask for a shell at the same time — so
     * a single slot let a later request overwrite an earlier token and made the
     * daemon's delivery look forged. Each token now keeps its own waiter.
     */
    private val pendingShellTokens = HashMap<String, CompletableDeferred<IVScreenPrivileged?>>()
    @Volatile
    private var pendingShellSource: String = "wireless_adb"

    @Volatile
    private var rootAvailableCache: Boolean? = null

    private val shellDeathRecipient = IBinder.DeathRecipient {
        Log.w(TAG, "Shell privileged Binder died")
        if (boundSource.get() != "shizuku") {
            boundService.set(null)
            boundSource.set("none")
            val recovering = lastAppContext?.let { WirelessAdbCoordinator.onShellDaemonDied(it) } == true
            VScreenEngine.onPrivilegedServiceLost("binder_died")
            if (!recovering) {
                PhoneRpcDispatcher.emitReadinessChanged()
            }
        }
    }

    private val serviceConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            val iface = if (service != null && service.pingBinder()) {
                IVScreenPrivileged.Stub.asInterface(service)
            } else {
                null
            }
            if (iface != null) {
                boundService.set(iface)
                boundSource.set("shizuku")
            }
            pendingShizukuBind?.complete(iface)
            pendingShizukuBind = null
            Log.i(TAG, "Shizuku privileged UserService connected: ${iface != null}")
            if (iface != null) {
                PhoneRpcDispatcher.onPrivilegeConnected()
            } else {
                PhoneRpcDispatcher.emitReadinessChanged()
            }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            if (boundSource.get() == "shizuku") {
                boundService.set(null)
                boundSource.set("none")
                VScreenEngine.onPrivilegedServiceLost("shizuku_disconnected")
            }
            Log.w(TAG, "Shizuku privileged UserService disconnected")
            PhoneRpcDispatcher.emitReadinessChanged()
        }
    }

    fun isApiSupported(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R

    fun isWirelessAdbActive(): Boolean {
        val svc = currentService() ?: return false
        return boundSource.get() == "wireless_adb" && svc.asBinder().pingBinder()
    }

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
     * Returns `"wireless_adb"`, `"shizuku"`, `"root"`, or `"none"`.
     */
    fun activeMode(): String {
        val svc = currentService()
        if (svc != null) {
            val src = boundSource.get()
            if (src == "wireless_adb" || src == "shizuku" || src == "root") {
                return src
            }
        }
        return when {
            isShizukuGranted() -> "shizuku"
            isRootAvailable() -> "root"
            else -> "none"
        }
    }

    fun isReady(): Boolean = isApiSupported() && activeMode() != "none"

    /**
     * Called by [VScreenBinderProvider] when [VScreenShellMain] delivers its
     * [IVScreenPrivileged] Binder after launch or loopback rebind.
     */
    internal fun onShellBinderRegistered(
        context: Context,
        token: String,
        binder: IBinder,
        daemonPort: Int,
    ): Boolean {
        lastAppContext = context.applicationContext
        synchronized(shellBindLock) {
            val pending = pendingShellTokens.remove(token)
            if (pending == null) {
                Log.w(TAG, "Rejected shell Binder registration with unknown token")
                return false
            }
            if (!binder.pingBinder()) {
                Log.w(TAG, "Rejected dead shell Binder")
                return false
            }
            val iface = IVScreenPrivileged.Stub.asInterface(binder) ?: return false
            try {
                binder.linkToDeath(shellDeathRecipient, 0)
            } catch (_: Throwable) {
            }
            val previousSource = boundSource.get()
            boundService.set(iface)
            boundSource.set(pendingShellSource)
            if (previousSource == "shizuku" && pendingShellSource != "shizuku") {
                unbindShizukuServiceOnly()
            }
            if (daemonPort in 1..65535) {
                AdbKeyStore.setLastDaemonPort(context, daemonPort)
            }
            pending.complete(iface)
            // A daemon can only serve one Binder, so every other waiter is
            // satisfied by this same registration instead of timing out.
            for ((_, other) in pendingShellTokens) {
                other.complete(iface)
            }
            pendingShellTokens.clear()
            Log.i(TAG, "Registered shell Binder via ${boundSource.get()} (port=$daemonPort)")
        }
        PhoneRpcDispatcher.onPrivilegeConnected()
        return true
    }

    /**
     * Attempts to re-attach to an already-running [VScreenShellMain] daemon over local
     * loopback using the persisted 256-bit daemon secret. Succeeds even when Wireless
     * Debugging has been turned off after initial activation.
     */
    suspend fun tryRebindRunningDaemon(
        context: Context,
        forceWirelessAdb: Boolean = false,
    ): IVScreenPrivileged? = withContext(Dispatchers.IO) {
        val app = context.applicationContext
        lastAppContext = app
        existingBoundService(forceWirelessAdb)?.let { return@withContext it }
        bootstrapMutex.withLock {
            tryRebindRunningDaemonLocked(app, forceWirelessAdb)
        }
    }

    private fun existingBoundService(forceWirelessAdb: Boolean): IVScreenPrivileged? =
        if (forceWirelessAdb) {
            if (isWirelessAdbActive()) currentService() else null
        } else {
            currentService()
        }

    private suspend fun tryRebindRunningDaemonLocked(
        app: Context,
        forceWirelessAdb: Boolean = false,
    ): IVScreenPrivileged? {
        existingBoundService(forceWirelessAdb)?.let { return it }
        val ports = linkedSetOf<Int>()
        val savedPort = AdbKeyStore.getLastDaemonPort(app)
        if (savedPort in 1..65535) ports.add(savedPort)
        try {
            val filePort = File(VScreenShellMain.PORT_FILE_PATH).readText().trim().toIntOrNull()
            if (filePort != null && filePort in 1..65535) ports.add(filePort)
        } catch (_: Throwable) {
        }
        if (ports.isEmpty()) return null

        val secret = AdbKeyStore.getOrCreateDaemonSecret(app)
        for (port in ports) {
            val (token, deferred) = prepareShellWait("wireless_adb")
            val requested = try {
                Socket().use { sock ->
                    sock.connect(InetSocketAddress("127.0.0.1", port), 800)
                    sock.soTimeout = 2_000
                    val writer = OutputStreamWriter(sock.getOutputStream())
                    val reader = BufferedReader(InputStreamReader(sock.getInputStream()))
                    writer.write("REBIND $secret $token\n")
                    writer.flush()
                    val reply = reader.readLine()?.trim()
                    reply == "OK"
                }
            } catch (_: Throwable) {
                false
            }
            if (requested) {
                val svc = withTimeoutOrNull(3_000L) { deferred.await() }
                if (svc != null) {
                    return svc
                }
            } else {
                clearShellWait(token)
            }
        }
        return null
    }

    /**
     * Connects to the device's local `_adb-tls-connect._tcp.` endpoint and launches
     * [VScreenShellMain] at `uid=2000` via `app_process`.
     */
    suspend fun bootstrapViaWirelessAdb(
        context: Context,
        endpoint: AdbMdnsDiscovery.Endpoint,
        forceWirelessAdb: Boolean = false,
    ): Pair<IVScreenPrivileged?, String?> = withContext(Dispatchers.IO) {
        val app = context.applicationContext
        lastAppContext = app
        existingBoundService(forceWirelessAdb)?.let { return@withContext Pair(it, null) }
        bootstrapMutex.withLock {
            bootstrapViaWirelessAdbLocked(app, endpoint, forceWirelessAdb)
        }
    }

    private suspend fun bootstrapViaWirelessAdbLocked(
        app: Context,
        endpoint: AdbMdnsDiscovery.Endpoint,
        forceWirelessAdb: Boolean = false,
    ): Pair<IVScreenPrivileged?, String?> {
        existingBoundService(forceWirelessAdb)?.let { return Pair(it, null) }

        val apkPath = app.applicationInfo.sourceDir
        if (apkPath.isNullOrBlank()) {
            return Pair(null, "Unable to locate Vibex APK path")
        }

        val secret = AdbKeyStore.getOrCreateDaemonSecret(app)
        val (token, deferred) = prepareShellWait("wireless_adb")
        val launchCmd = buildShellLaunchCommand(app.packageName, apkPath, token, secret)

        try {
            AdbTlsClient.connect(app, endpoint.host, endpoint.port).use { adb ->
                val out = adb.execShell(launchCmd, maxWaitMs = 8_000)
                Log.i(TAG, "Wireless ADB bootstrap output: ${out.trim()}")
            }
        } catch (t: Throwable) {
            clearShellWait(token)
            return Pair(null, t.message ?: "Wireless ADB connection failed")
        }

        return awaitBootstrapDeliveryLocked(app, token, deferred, forceWirelessAdb)
    }

    internal enum class LocalTcpAction {
        /** Reuse the already-bound service without touching loopback ADB. */
        REUSE_EXISTING,
        /** Complete local TCP RSA authorization only, then reuse the active daemon. */
        AUTHORIZE_ONLY,
        /** Authorize over local TCP and launch the shell daemon. */
        BOOTSTRAP_DAEMON,
    }

    internal fun decideLocalTcpAction(
        hasExistingService: Boolean,
        requireLocalAuth: Boolean,
    ): LocalTcpAction = when {
        !hasExistingService -> LocalTcpAction.BOOTSTRAP_DAEMON
        requireLocalAuth -> LocalTcpAction.AUTHORIZE_ONLY
        else -> LocalTcpAction.REUSE_EXISTING
    }

    /**
     * Connects to `adbd` listening on local loopback TCP (`127.0.0.1:[port]`) via classic
     * ADB RSA authentication and launches [VScreenShellMain] at `uid=2000`.
     *
     * Because loopback TCP does not depend on Wi-Fi or Wireless Debugging mDNS, this lets
     * the virtual-screen service start and self-heal on cellular-only connections until the
     * next device reboot.
     *
     * When [requireLocalAuth] is `true` and a privileged daemon is already active, this still
     * completes the loopback RSA handshake (prompting if [allowPrompt] is `true`) and persists
     * `local_adb_authorized = true` without restarting the running daemon.
     */
    suspend fun bootstrapViaLocalTcp(
        context: Context,
        port: Int = AdbKeyStore.getLocalTcpPort(context),
        allowPrompt: Boolean = false,
        forceWirelessAdb: Boolean = false,
        requireLocalAuth: Boolean = false,
        onAwaitingUserApproval: (() -> Unit)? = null,
    ): Pair<IVScreenPrivileged?, String?> = withContext(Dispatchers.IO) {
        val app = context.applicationContext
        lastAppContext = app
        if (!requireLocalAuth) {
            existingBoundService(forceWirelessAdb)?.let { return@withContext Pair(it, null) }
        }
        bootstrapMutex.withLock {
            bootstrapViaLocalTcpLocked(
                app = app,
                port = port,
                allowPrompt = allowPrompt,
                forceWirelessAdb = forceWirelessAdb,
                requireLocalAuth = requireLocalAuth,
                onAwaitingUserApproval = onAwaitingUserApproval,
            )
        }
    }

    private suspend fun bootstrapViaLocalTcpLocked(
        app: Context,
        port: Int,
        allowPrompt: Boolean = false,
        forceWirelessAdb: Boolean = false,
        requireLocalAuth: Boolean = false,
        onAwaitingUserApproval: (() -> Unit)? = null,
    ): Pair<IVScreenPrivileged?, String?> {
        val existingService = existingBoundService(forceWirelessAdb)
        when (decideLocalTcpAction(existingService != null, requireLocalAuth)) {
            LocalTcpAction.REUSE_EXISTING -> {
                return Pair(existingService, null)
            }

            LocalTcpAction.AUTHORIZE_ONLY -> {
                return try {
                    AdbTlsClient.connectLocalTcp(
                        context = app,
                        port = port,
                        allowPrompt = allowPrompt,
                        onAwaitingUserApproval = onAwaitingUserApproval,
                    ).use { adb ->
                        Log.i(TAG, "Local TCP ADB (:$port) authorized while daemon active (${adb.banner})")
                    }
                    Pair(existingService, null)
                } catch (auth: AdbAuthRequiredException) {
                    Pair(null, auth.message ?: "Local ADB authorization required")
                } catch (t: Throwable) {
                    Pair(null, t.message ?: "Local TCP ADB connection failed")
                }
            }

            LocalTcpAction.BOOTSTRAP_DAEMON -> Unit
        }

        val apkPath = app.applicationInfo.sourceDir
        if (apkPath.isNullOrBlank()) {
            return Pair(null, "Unable to locate Vibex APK path")
        }

        val secret = AdbKeyStore.getOrCreateDaemonSecret(app)
        val (token, deferred) = prepareShellWait("wireless_adb")
        val launchCmd = buildShellLaunchCommand(app.packageName, apkPath, token, secret)

        try {
            AdbTlsClient.connectLocalTcp(
                context = app,
                port = port,
                allowPrompt = allowPrompt,
                onAwaitingUserApproval = onAwaitingUserApproval,
            ).use { adb ->
                val out = adb.execShell(launchCmd, maxWaitMs = 8_000)
                Log.i(TAG, "Local TCP ADB (:$port) bootstrap output: ${out.trim()}")
            }
        } catch (auth: AdbAuthRequiredException) {
            clearShellWait(token)
            return Pair(null, auth.message ?: "Local ADB authorization required")
        } catch (t: Throwable) {
            clearShellWait(token)
            return Pair(null, t.message ?: "Local TCP ADB connection failed")
        }

        return awaitBootstrapDeliveryLocked(app, token, deferred, forceWirelessAdb)
    }

    private suspend fun awaitBootstrapDeliveryLocked(
        app: Context,
        token: String,
        deferred: CompletableDeferred<IVScreenPrivileged?>,
        forceWirelessAdb: Boolean,
    ): Pair<IVScreenPrivileged?, String?> {
        val svc = withTimeoutOrNull(8_000L) { deferred.await() }
        if (svc != null) {
            return Pair(svc, null)
        }
        clearShellWait(token)

        // The daemon may be up but have missed the Binder hand-off (a cold
        // ContentProvider, a ROM that dropped the external call). It publishes
        // its loopback port, so one rebind turns that into a working service
        // instead of a dead end.
        val rebound = tryRebindRunningDaemonLocked(app, forceWirelessAdb = forceWirelessAdb)
        if (rebound != null) {
            return Pair(rebound, null)
        }
        val tail = readBootstrapLogTail()
        val detail = if (tail.isNotBlank()) " ($tail)" else ""
        return Pair(null, "Timed out waiting for virtual-screen shell service$detail")
    }

    /**
     * Returns the bound [IVScreenPrivileged] service, connecting on demand via:
     * 1. Existing bound Binder
     * 2. Running shell daemon loopback rebind
     * 3. Local loopback TCP ADB (`127.0.0.1:5555`, silent RSA auth — works on cellular)
     * 4. Built-in Wireless ADB TLS (auto-enabling Wireless Debugging on Wi-Fi when permitted)
     * 5. Shizuku UserService
     * 6. Root `su 2000` / `su 0` shell bootstrap
     */
    suspend fun ensureBound(context: Context): IVScreenPrivileged? {
        val app = context.applicationContext
        lastAppContext = app
        currentService()?.let { return it }
        return bootstrapMutex.withLock {
            ensureBoundLocked(app)
        }
    }

    private suspend fun ensureBoundLocked(app: Context): IVScreenPrivileged? {
        currentService()?.let { return it }

        // 1. Rebind running shell daemon if alive (works even with wireless debugging off)
        tryRebindRunningDaemonLocked(app)?.let { return it }

        // 2. Local loopback TCP ADB (works without Wi-Fi once port 5555 is open & authorized)
        val localPort = AdbKeyStore.getLocalTcpPort(app)
        val localOpen = withContext(Dispatchers.IO) { AdbTlsClient.isLocalTcpPortListening(localPort) }
        WirelessAdbCoordinator.updateLocalTcpPortOpenCache(localOpen)
        if (localOpen) {
            val (svc, err) = bootstrapViaLocalTcpLocked(app, localPort, allowPrompt = false)
            if (svc != null) return svc
            if (err != null) {
                Log.d(TAG, "Silent local TCP ADB bootstrap skipped: $err")
            }
        }

        // 3. Built-in Wireless ADB if already paired and Wi-Fi / connect service is live
        if (AdbKeyStore.isPaired(app)) {
            var ep = WirelessAdbCoordinator.currentConnectEndpoint()
                ?: AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 2_000L)
            if (ep == null &&
                AdbKeyStore.isWifiConnected(app) &&
                !AdbKeyStore.isWirelessDebuggingEnabled(app) &&
                AdbKeyStore.tryEnableWirelessDebugging(app)
            ) {
                Log.i(TAG, "Re-enabled Wireless Debugging via WRITE_SECURE_SETTINGS on Wi-Fi")
                delay(1_200L)
                ep = AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 3_000L)
            }
            if (ep != null) {
                val (svc, _) = bootstrapViaWirelessAdbLocked(app, ep)
                if (svc != null) return svc
            }
        }

        // 4. Shizuku UserService
        if (isShizukuGranted()) {
            ensureShizukuBound(app)?.let { return it }
        }

        // 5. Root shell bootstrap
        if (isRootAvailable()) {
            bootstrapViaRootLocked(app)?.let { return it }
        }

        return null
    }

    /**
     * Explicitly binds the Shizuku privileged UserService and makes it the active
     * channel even when another privilege mode (e.g. Wireless ADB) is already bound.
     */
    suspend fun switchToShizuku(context: Context): IVScreenPrivileged? {
        if (!isShizukuGranted()) return null
        return ensureShizukuBound(context.applicationContext, forceSwitch = true)
    }

    private suspend fun ensureShizukuBound(
        context: Context,
        forceSwitch: Boolean = false,
    ): IVScreenPrivileged? {
        val deferred = synchronized(this) {
            if (forceSwitch) {
                if (boundSource.get() == "shizuku") {
                    currentService()?.let { return it }
                }
            } else {
                currentService()?.let { return it }
            }
            val existingDeferred = pendingShizukuBind
            if (existingDeferred != null && !existingDeferred.isCompleted) {
                existingDeferred
            } else {
                val created = CompletableDeferred<IVScreenPrivileged?>()
                pendingShizukuBind = created
                val args = Shizuku.UserServiceArgs(
                    ComponentName(context.packageName, VScreenPrivilegedService::class.java.name),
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
                    pendingShizukuBind = null
                    created.complete(null)
                }
                created
            }
        }
        return withTimeoutOrNull(8_000L) { deferred.await() }
    }

    private suspend fun bootstrapViaRootLocked(context: Context): IVScreenPrivileged? = withContext(Dispatchers.IO) {
        val apkPath = context.applicationInfo.sourceDir ?: return@withContext null
        val secret = AdbKeyStore.getOrCreateDaemonSecret(context)
        val (token, deferred) = prepareShellWait("root")
        val launchCmd = buildShellLaunchCommand(context.packageName, apkPath, token, secret)
        val out = runSuCommand(launchCmd)
        if (out == null) {
            clearShellWait(token)
            return@withContext null
        }
        val svc = withTimeoutOrNull(8_000L) { deferred.await() }
        if (svc == null) {
            clearShellWait(token)
        }
        svc
    }

    private fun prepareShellWait(source: String): Pair<String, CompletableDeferred<IVScreenPrivileged?>> {
        val bytes = ByteArray(24)
        SecureRandom().nextBytes(bytes)
        val token = bytes.joinToString("") { "%02x".format(it) }
        val deferred = CompletableDeferred<IVScreenPrivileged?>()
        synchronized(shellBindLock) {
            pendingShellTokens[token] = deferred
            pendingShellSource = source
        }
        return token to deferred
    }

    private fun clearShellWait(token: String) {
        synchronized(shellBindLock) {
            pendingShellTokens.remove(token)?.complete(null)
        }
    }

    internal fun buildShellLaunchCommand(
        packageName: String,
        apkPath: String,
        oneTimeToken: String,
        daemonSecret: String,
    ): String {
        val quotedApk = apkPath.replace("'", "'\\''")
        val cfg = VScreenShellMain.BOOTSTRAP_CFG_PATH
        val pidFile = VScreenShellMain.PID_FILE_PATH
        val logFile = VScreenShellMain.LOG_FILE_PATH
        val prevLogFile = VScreenShellMain.PREV_LOG_FILE_PATH
        val mainClass = VScreenShellMain::class.java.name
        return buildString {
            append("umask 077; ")
            // Preserve the previous non-empty daemon log across automatic restarts so
            // unexpected exits remain diagnosable, then create a world-readable log file
            // (shell umask 077 would otherwise create it 0600 and hide failures from the app).
            append("if [ -s '$logFile' ]; then mv '$logFile' '$prevLogFile' 2>/dev/null || true; chmod 0644 '$prevLogFile' 2>/dev/null || true; fi; ")
            append(": > '$logFile'; chmod 0644 '$logFile' 2>/dev/null || true; ")
            append("printf '%s\\n%s\\n' '$oneTimeToken' '$daemonSecret' > '$cfg'; ")
            append("if [ -f '$pidFile' ]; then kill $(cat '$pidFile') 2>/dev/null || true; fi; ")
            append("if command -v setsid >/dev/null 2>&1; then ")
            append("CLASSPATH='$quotedApk' setsid app_process /system/bin --nice-name=vibex_vscreen_svc $mainClass $packageName < '$cfg' > '$logFile' 2>&1 & ")
            append("else ")
            append("CLASSPATH='$quotedApk' nohup app_process /system/bin --nice-name=vibex_vscreen_svc $mainClass $packageName < '$cfg' > '$logFile' 2>&1 & ")
            append("fi; ")
            // Give setsid/nohup a moment to detach before the ADB shell stream closes.
            append("sleep 0.25 2>/dev/null || true; ")
            append("echo VIBEX_LAUNCHED")
        }
    }

    private fun readBootstrapLogTail(): String {
        return try {
            val f = File(VScreenShellMain.LOG_FILE_PATH)
            if (!f.exists()) return ""
            f.readLines()
                .filter { it.isNotBlank() }
                .takeLast(3)
                .joinToString(" | ")
                .take(240)
        } catch (_: Throwable) {
            ""
        }
    }

    fun currentService(): IVScreenPrivileged? {
        val svc = boundService.get() ?: return null
        return if (svc.asBinder().pingBinder()) {
            svc
        } else {
            val prevSource = boundSource.getAndSet("none")
            if (boundService.compareAndSet(svc, null)) {
                if (prevSource != "shizuku") {
                    lastAppContext?.let { WirelessAdbCoordinator.onShellDaemonDied(it) }
                }
                VScreenEngine.onPrivilegedServiceLost("binder_ping_failed")
            }
            null
        }
    }

    private fun unbindShizukuServiceOnly() {
        val args = userServiceArgs
        if (args != null) {
            try {
                Shizuku.unbindUserService(args, serviceConnection, true)
            } catch (t: Throwable) {
                Log.w(TAG, "unbindUserService failed", t)
            }
            userServiceArgs = null
        }
    }

    fun unbind() {
        unbindShizukuServiceOnly()
        boundService.set(null)
        boundSource.set("none")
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
