package ai.vibex.mobile.vscreen.adb

import ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher
import ai.vibex.mobile.vscreen.core.VScreenEngine
import ai.vibex.mobile.vscreen.priv.PrivilegeBridge
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.provider.Settings
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/**
 * Coordinates the built-in Wireless Debugging self-pairing, local TCP ADB (`127.0.0.1:5555`)
 * offline keepalive, and automatic recovery of the local `app_process` service.
 */
object WirelessAdbCoordinator {
    private const val TAG = "VibexWirelessAdb"

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val pairingActive = AtomicBoolean(false)
    private val networkObserverRegistered = AtomicBoolean(false)
    private val recoveryLock = Any()
    private val recoveryInFlight = AtomicBoolean(false)
    private val keepCapabilityDuringRecovery = AtomicBoolean(false)
    private val localTcpEnableInFlight = AtomicBoolean(false)
    private val statusMessage = AtomicReference<String?>(null)
    private val latestPairingEndpoint = AtomicReference<AdbMdnsDiscovery.Endpoint?>(null)
    private val latestConnectEndpoint = AtomicReference<AdbMdnsDiscovery.Endpoint?>(null)
    @Volatile
    private var cachedLocalTcpPortOpen: Boolean = false

    fun init(context: Context) {
        val app = context.applicationContext
        if (networkObserverRegistered.compareAndSet(false, true)) {
            registerWifiObserver(app)
            refreshLocalAdbStateAsync(app)
        }
    }

    fun isPairingActive(): Boolean = pairingActive.get()

    fun currentStatusMessage(): String? = statusMessage.get()

    fun currentPairingEndpoint(): AdbMdnsDiscovery.Endpoint? = latestPairingEndpoint.get()

    fun currentConnectEndpoint(): AdbMdnsDiscovery.Endpoint? = latestConnectEndpoint.get()

    fun isLocalTcpPortOpenCached(): Boolean = cachedLocalTcpPortOpen

    internal fun isCapabilityPreservedDuringRecovery(): Boolean =
        recoveryInFlight.get() && keepCapabilityDuringRecovery.get()

    internal fun shouldDeferUnreadyOnDaemonDeath(
        apiSupported: Boolean,
        enabledByUser: Boolean,
        pairingActive: Boolean,
        localTcpEnableInFlight: Boolean,
        localTcpPortOpen: Boolean,
        localTcpAuthorized: Boolean,
        adbPaired: Boolean,
    ): Boolean {
        if (!apiSupported || !enabledByUser) return false
        if (pairingActive || localTcpEnableInFlight) return false
        return localTcpPortOpen || localTcpAuthorized || adbPaired
    }

    internal fun updateLocalTcpPortOpenCache(open: Boolean) {
        val prev = cachedLocalTcpPortOpen
        cachedLocalTcpPortOpen = open
        if (prev != open) {
            PhoneRpcDispatcher.emitReadinessChanged()
        }
    }

    fun refreshLocalAdbStateAsync(context: Context) {
        val app = context.applicationContext
        scope.launch {
            val port = AdbKeyStore.getLocalTcpPort(app)
            val open = AdbTlsClient.isLocalTcpPortListening(port)
            val prev = cachedLocalTcpPortOpen
            cachedLocalTcpPortOpen = open
            if (prev != open) {
                PhoneRpcDispatcher.emitReadinessChanged()
            }
        }
    }

    internal fun setPairingActive(active: Boolean) {
        pairingActive.set(active)
        PhoneRpcDispatcher.emitReadinessChanged()
    }

    internal fun setStatusMessage(msg: String?) {
        statusMessage.set(msg)
        PhoneRpcDispatcher.emitReadinessChanged()
    }

    internal fun onPairingEndpointFound(endpoint: AdbMdnsDiscovery.Endpoint) {
        latestPairingEndpoint.set(endpoint)
        setStatusMessage("Pairing port :${endpoint.port} found — enter the 6-digit code in the notification")
    }

    internal fun onPairingEndpointLost(serviceName: String) {
        val current = latestPairingEndpoint.get()
        if (current != null && current.serviceName == serviceName) {
            latestPairingEndpoint.set(null)
            if (pairingActive.get()) {
                setStatusMessage("Waiting for pairing dialog in Developer Options → Wireless debugging")
            }
        }
    }

    internal fun onConnectEndpointFound(endpoint: AdbMdnsDiscovery.Endpoint) {
        latestConnectEndpoint.set(endpoint)
    }

    internal fun onConnectEndpointLost(serviceName: String) {
        val current = latestConnectEndpoint.get()
        if (current != null && current.serviceName == serviceName) {
            latestConnectEndpoint.set(null)
        }
    }

    /**
     * Called when the shell privileged Binder dies (for instance when `adbd` restarts or
     * the OEM reaps the background `app_process`). Attempts fast silent background recovery
     * over local TCP `:5555` (works on cellular) or Wireless Debugging (when Wi-Fi is available).
     *
     * Returns `true` when silent recovery has been scheduled (or is already running) so the
     * caller can avoid transiently withdrawing `android_vscreen.v1` during the short self-heal
     * window; if recovery fails, [scheduleSilentRecovery] emits readiness `false` on exit.
     */
    internal fun onShellDaemonDied(context: Context): Boolean {
        val app = context.applicationContext
        val canRecoverSilently = shouldDeferUnreadyOnDaemonDeath(
            apiSupported = PrivilegeBridge.isApiSupported(),
            enabledByUser = VScreenEngine.isEnabledByUser(app),
            pairingActive = pairingActive.get(),
            localTcpEnableInFlight = localTcpEnableInFlight.get(),
            localTcpPortOpen = cachedLocalTcpPortOpen,
            localTcpAuthorized = AdbKeyStore.isLocalTcpAuthorized(app),
            adbPaired = AdbKeyStore.isPaired(app),
        )
        if (!canRecoverSilently) {
            return false
        }
        return scheduleSilentRecovery(
            app = app,
            delayMs = 250L,
            reason = "binder_died",
            preserveCapability = true,
        )
    }

    private fun registerWifiObserver(app: Context) {
        val cm = app.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        val request = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .build()
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                Log.i(TAG, "Wi-Fi available; checking virtual-screen service recovery")
                scheduleSilentRecovery(app, delayMs = 1_800L, reason = "wifi_available")
            }

            override fun onLost(network: Network) {
                Log.i(TAG, "Wi-Fi lost; probing local TCP keepalive")
                latestConnectEndpoint.set(null)
                scheduleSilentRecovery(app, delayMs = 2_000L, reason = "wifi_lost")
            }
        }
        try {
            cm.registerNetworkCallback(request, callback)
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to register Wi-Fi NetworkCallback: ${t.message}")
        }
    }

    private fun scheduleSilentRecovery(
        app: Context,
        delayMs: Long,
        reason: String,
        preserveCapability: Boolean = false,
    ): Boolean {
        if (pairingActive.get() || localTcpEnableInFlight.get()) return false
        synchronized(recoveryLock) {
            if (recoveryInFlight.get()) {
                if (preserveCapability) {
                    keepCapabilityDuringRecovery.set(true)
                }
                return true
            }
            recoveryInFlight.set(true)
            keepCapabilityDuringRecovery.set(preserveCapability)
        }
        scope.launch {
            try {
                if (delayMs > 0) delay(delayMs)
                val port = AdbKeyStore.getLocalTcpPort(app)
                cachedLocalTcpPortOpen = AdbTlsClient.isLocalTcpPortListening(port)

                if (!VScreenEngine.isEnabledByUser(app) || PrivilegeBridge.isReady()) {
                    return@launch
                }

                // Attempt 1
                var svc = attemptSilentRecoveryOnce(app, reason)
                if (svc == null && !PrivilegeBridge.isReady()) {
                    // Brief second pass in case `adbd` was still restarting right after a network change.
                    delay(2_500L)
                    cachedLocalTcpPortOpen = AdbTlsClient.isLocalTcpPortListening(port)
                    if (VScreenEngine.isEnabledByUser(app) && !PrivilegeBridge.isReady()) {
                        svc = attemptSilentRecoveryOnce(app, "${reason}_retry")
                    }
                }
                if (svc != null) {
                    setStatusMessage(null)
                    Log.i(TAG, "Silent recovery succeeded ($reason)")
                } else {
                    Log.w(TAG, "Silent recovery ($reason) could not restore privileged service")
                }
            } catch (t: Throwable) {
                Log.w(TAG, "Silent recovery ($reason) failed: ${t.message}")
            } finally {
                synchronized(recoveryLock) {
                    keepCapabilityDuringRecovery.set(false)
                    recoveryInFlight.set(false)
                }
                PhoneRpcDispatcher.emitReadinessChanged()
            }
        }
        return true
    }

    private suspend fun attemptSilentRecoveryOnce(
        app: Context,
        reason: String,
    ): ai.vibex.mobile.vscreen.IVScreenPrivileged? {
        // 1. Rebind running daemon if it survived.
        PrivilegeBridge.tryRebindRunningDaemon(app)?.let { return it }

        // 2. Local loopback TCP ADB (127.0.0.1:5555) — works without Wi-Fi on pure cellular.
        val port = AdbKeyStore.getLocalTcpPort(app)
        if (AdbTlsClient.isLocalTcpPortListening(port)) {
            cachedLocalTcpPortOpen = true
            val (svc, err) = PrivilegeBridge.bootstrapViaLocalTcp(app, port, allowPrompt = false)
            if (svc != null) return svc
            if (err != null) {
                Log.d(TAG, "Silent local TCP recovery ($reason) skipped: $err")
            }
        } else {
            cachedLocalTcpPortOpen = false
        }

        // 3. Wireless Debugging on Wi-Fi (auto-reenable via WRITE_SECURE_SETTINGS if granted).
        if (AdbKeyStore.isPaired(app) && AdbKeyStore.isWifiConnected(app)) {
            if (!AdbKeyStore.isWirelessDebuggingEnabled(app) &&
                AdbKeyStore.tryEnableWirelessDebugging(app)
            ) {
                Log.i(TAG, "Auto-enabled Wireless Debugging via WRITE_SECURE_SETTINGS ($reason)")
                delay(1_500L)
            }
            val ep = latestConnectEndpoint.get()
                ?: AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 3_500L)
            if (ep != null) {
                latestConnectEndpoint.set(ep)
                val (svc, _) = PrivilegeBridge.bootstrapViaWirelessAdb(app, ep)
                if (svc != null) return svc
            }
        }
        return null
    }

    /**
     * Enables and authorizes local loopback TCP ADB (`127.0.0.1:5555`) so the virtual-screen
     * service can keep running and self-heal over cellular without Wi-Fi (until next reboot).
     *
     * Flow:
     * 1. If `127.0.0.1:5555` is already open (e.g. via `adb tcpip 5555` from a PC), connect
     *    directly and prompt for one-time USB debugging authorization if needed.
     * 2. Otherwise, if Wireless Debugging is paired and reachable on Wi-Fi, ask `adbd` to
     *    switch into `tcpip:5555` mode right on the device, wait for `:5555` to come up,
     *    then authorize and start the service.
     */
    fun enableOfflineLocalAdbAsync(context: Context) {
        val app = context.applicationContext
        if (!localTcpEnableInFlight.compareAndSet(false, true)) return
        scope.launch {
            try {
                val port = AdbKeyStore.getLocalTcpPort(app)
                setStatusMessage("Checking local ADB port :$port...")

                var listening = AdbTlsClient.isLocalTcpPortListening(port)
                if (!listening && AdbKeyStore.isPaired(app)) {
                    var ep = latestConnectEndpoint.get()
                        ?: AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 3_500L)
                    if (ep == null &&
                        AdbKeyStore.isWifiConnected(app) &&
                        !AdbKeyStore.isWirelessDebuggingEnabled(app) &&
                        AdbKeyStore.tryEnableWirelessDebugging(app)
                    ) {
                        delay(1_500L)
                        ep = AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 4_000L)
                    }

                    if (ep != null) {
                        latestConnectEndpoint.set(ep)
                        setStatusMessage("Enabling local ADB port :$port...")
                        try {
                            AdbTlsClient.connect(app, ep.host, ep.port).use { adb ->
                                val reply = adb.enableTcpIp(port)
                                Log.i(TAG, "Wireless ADB tcpip:$port reply: ${reply.trim()}")
                            }
                            // Wait for init to respawn adbd on 127.0.0.1:<port>.
                            for (attempt in 1..18) {
                                delay(350L)
                                if (AdbTlsClient.isLocalTcpPortListening(port)) {
                                    listening = true
                                    break
                                }
                            }
                        } catch (t: Throwable) {
                            Log.w(TAG, "On-device tcpip:$port activation failed: ${t.message}")
                        }
                    }
                }

                cachedLocalTcpPortOpen = listening
                if (!listening) {
                    setStatusMessage(
                        "Local ADB port :$port is not open. Connect Wi-Fi to activate on-device, or run 'adb tcpip $port' from a computer over USB.",
                    )
                    PhoneRpcDispatcher.emitReadinessChanged()
                    return@launch
                }

                setStatusMessage("Connecting to local ADB port :$port...")
                val (svc, err) = PrivilegeBridge.bootstrapViaLocalTcp(
                    context = app,
                    port = port,
                    allowPrompt = true,
                    forceWirelessAdb = true,
                    requireLocalAuth = true,
                    onAwaitingUserApproval = {
                        setStatusMessage("Check 'Always allow' and tap Allow on the USB debugging dialog")
                    },
                )
                if (svc != null) {
                    cachedLocalTcpPortOpen = true
                    setStatusMessage(null)
                    WirelessAdbPairingService.notifyReadyAndStop(app)
                } else {
                    val detail = err ?: "Failed to connect to local ADB port :$port"
                    Log.w(TAG, "Local ADB :$port bootstrap failed: $detail")
                    if (detail.contains("authorization", ignoreCase = true) ||
                        detail.contains("rejected", ignoreCase = true) ||
                        detail.contains("timed out", ignoreCase = true) ||
                        detail.contains("timeout", ignoreCase = true)
                    ) {
                        setStatusMessage("Local ADB authorization was cancelled or timed out. Tap again and choose 'Always allow'.")
                    } else {
                        setStatusMessage("Failed to connect to local ADB port :$port. Check USB debugging and retry.")
                    }
                }
                PhoneRpcDispatcher.emitReadinessChanged()
            } finally {
                localTcpEnableInFlight.set(false)
            }
        }
    }

    /**
     * Starts the foreground pairing discovery service and opens Android's
     * Developer Options so the user can tap "Pair device with pairing code".
     */
    fun startPairing(context: Context, openSettings: Boolean = true) {
        val app = context.applicationContext
        latestPairingEndpoint.set(null)
        pairingActive.set(true)
        setStatusMessage("Open Wireless debugging and tap \"Pair device with pairing code\"")
        WirelessAdbPairingService.start(app)
        if (openSettings) {
            openDeveloperOptions(app)
        }
    }

    fun cancelPairing(context: Context) {
        val app = context.applicationContext
        pairingActive.set(false)
        latestPairingEndpoint.set(null)
        setStatusMessage(null)
        WirelessAdbPairingService.stop(app)
    }

    /**
     * Attempts to attach to an already-running shell daemon, connect over local TCP
     * (`127.0.0.1:5555`, works without Wi-Fi), or connect to `_adb-tls-connect._tcp.`
     * when the device is already paired.
     */
    fun connectOrBootstrapAsync(context: Context, openSettingsIfMissing: Boolean = true) {
        val app = context.applicationContext
        scope.launch {
            setStatusMessage("Connecting to built-in virtual-screen service...")
            // 1. Fast path: rebind already-running shell daemon (works even with Wi-Fi debugging off).
            val rebound = PrivilegeBridge.tryRebindRunningDaemon(app, forceWirelessAdb = true)
            if (rebound != null) {
                setStatusMessage(null)
                PhoneRpcDispatcher.emitReadinessChanged()
                return@launch
            }

            // 2. Local loopback TCP ADB (127.0.0.1:5555) — works even without Wi-Fi.
            val localPort = AdbKeyStore.getLocalTcpPort(app)
            val localOpen = AdbTlsClient.isLocalTcpPortListening(localPort)
            cachedLocalTcpPortOpen = localOpen
            if (localOpen) {
                val (localSvc, localErr) = PrivilegeBridge.bootstrapViaLocalTcp(
                    context = app,
                    port = localPort,
                    allowPrompt = true,
                    forceWirelessAdb = true,
                    onAwaitingUserApproval = {
                        setStatusMessage("Check 'Always allow' and tap Allow on the USB debugging dialog")
                    },
                )
                if (localSvc != null) {
                    setStatusMessage(null)
                    WirelessAdbPairingService.notifyReadyAndStop(app)
                    PhoneRpcDispatcher.emitReadinessChanged()
                    return@launch
                }
                Log.w(TAG, "Local TCP ADB :$localPort connect fallback failed: $localErr")
            }

            // 3. Discover local _adb-tls-connect._tcp. (auto-enabling on Wi-Fi if permitted)
            var usedCachedEndpoint = false
            var endpoint = latestConnectEndpoint.get()?.also { usedCachedEndpoint = true }
                ?: AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 3_000L)
            if (endpoint == null &&
                AdbKeyStore.isWifiConnected(app) &&
                !AdbKeyStore.isWirelessDebuggingEnabled(app) &&
                AdbKeyStore.tryEnableWirelessDebugging(app)
            ) {
                Log.i(TAG, "Re-enabled Wireless Debugging via WRITE_SECURE_SETTINGS during connect")
                delay(1_500L)
                endpoint = AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 4_000L)
            }
            if (endpoint == null) {
                setStatusMessage("Wireless debugging is off. Enable it in Developer Options, then tap Start.")
                if (openSettingsIfMissing) {
                    openDeveloperOptions(app)
                }
                return@launch
            }
            latestConnectEndpoint.set(endpoint)

            // 4. Bootstrap VScreenShellMain via mutual TLS ADB
            var result = PrivilegeBridge.bootstrapViaWirelessAdb(app, endpoint, forceWirelessAdb = true)
            if (result.first == null && usedCachedEndpoint) {
                Log.i(TAG, "Cached connect endpoint :${endpoint.port} failed (${result.second}); refreshing via mDNS")
                latestConnectEndpoint.set(null)
                val refreshed = AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 4_000L)
                if (refreshed != null && refreshed.port != endpoint.port) {
                    endpoint = refreshed
                    latestConnectEndpoint.set(refreshed)
                    result = PrivilegeBridge.bootstrapViaWirelessAdb(app, refreshed, forceWirelessAdb = true)
                }
            }

            if (result.first != null) {
                setStatusMessage(null)
                WirelessAdbPairingService.notifyReadyAndStop(app)
            } else {
                val err = result.second ?: "Failed to start built-in service"
                Log.w(TAG, "Wireless ADB bootstrap failed: $err")
                if (err.contains("TLS", ignoreCase = true) ||
                    err.contains("AUTH", ignoreCase = true) ||
                    err.contains("certificate", ignoreCase = true) ||
                    err.contains("rejected", ignoreCase = true)
                ) {
                    AdbKeyStore.setPaired(app, false)
                    latestConnectEndpoint.set(null)
                    setStatusMessage("Pairing expired or revoked. Tap Pair to re-pair with a 6-digit code.")
                } else if (err.contains("ECONNREFUSED", ignoreCase = true) ||
                    err.contains("Connection refused", ignoreCase = true) ||
                    err.contains("failed to connect", ignoreCase = true)
                ) {
                    latestConnectEndpoint.set(null)
                    setStatusMessage("Wireless debugging port is unreachable. Make sure Wireless debugging is on, then tap Start.")
                } else if (err.contains("timed out", ignoreCase = true) ||
                    err.contains("timeout", ignoreCase = true)
                ) {
                    setStatusMessage("Connection timed out. Make sure Wireless debugging is on and try again.")
                } else {
                    setStatusMessage("Failed to start built-in service. Check Wireless debugging and retry.")
                }
            }
            PhoneRpcDispatcher.emitReadinessChanged()
        }
    }

    /**
     * Called when the user submits the 6-digit pairing code (or optional `port:code`
     * / `port code`) from the notification's inline `RemoteInput` action.
     */
    fun submitPairingCode(
        context: Context,
        rawCode: String,
        onComplete: (() -> Unit)? = null,
    ) {
        val app = context.applicationContext
        val parsed = parsePairingInput(rawCode)
        if (parsed == null) {
            val msg = "请输入 6 位配对码（或 端口:配对码，例如 33553:123456）"
            setStatusMessage(msg)
            WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = true)
            onComplete?.invoke()
            return
        }
        val (explicitPort, code) = parsed

        scope.launch {
            try {
                setStatusMessage("正在发现配对端口并配对...")
                WirelessAdbPairingService.updateNotification(
                    app,
                    "正在连接本机无线调试并配对...",
                    allowCodeInput = false,
                )

                var usedCachedEndpoint = false
                var endpoint: AdbMdnsDiscovery.Endpoint? = if (explicitPort != null) {
                    AdbMdnsDiscovery.Endpoint(
                        host = "127.0.0.1",
                        port = explicitPort,
                        serviceName = "manual",
                        serviceType = AdbMdnsDiscovery.SERVICE_PAIRING,
                    )
                } else {
                    val cached = latestPairingEndpoint.get()
                    if (cached != null) {
                        usedCachedEndpoint = true
                        cached
                    } else {
                        AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_PAIRING, 6_000L)
                    }
                }

                if (endpoint == null) {
                    val msg = "未发现配对端口，请保持「使用配对码配对设备」弹窗开启后重试（也可直接输入 端口:配对码）"
                    setStatusMessage(msg)
                    WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = true)
                    return@launch
                }

                setStatusMessage("正在配对 :${endpoint.port}...")
                var pairResult = AdbPairingClient.pair(app, endpoint.host, endpoint.port, code)

                // If a cached mDNS port belonged to a previously closed dialog, refresh via mDNS once.
                if (!pairResult.ok && usedCachedEndpoint) {
                    Log.i(TAG, "Cached pairing endpoint :${endpoint.port} failed (${pairResult.message}); refreshing via mDNS")
                    latestPairingEndpoint.set(null)
                    val refreshed = AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_PAIRING, 6_000L)
                    if (refreshed != null && refreshed.port != endpoint.port) {
                        endpoint = refreshed
                        latestPairingEndpoint.set(refreshed)
                        setStatusMessage("正在配对新端口 :${refreshed.port}...")
                        pairResult = AdbPairingClient.pair(app, refreshed.host, refreshed.port, code)
                    }
                }

                if (!pairResult.ok) {
                    val msg = "配对失败：${pairResult.message}（请核对 6 位配对码后重试）"
                    Log.w(TAG, msg)
                    setStatusMessage(msg)
                    WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = true)
                    return@launch
                }

                setStatusMessage("配对成功，正在启动内置虚拟副屏服务...")
                WirelessAdbPairingService.updateNotification(
                    app,
                    "配对成功，正在启动内置虚拟副屏服务...",
                    allowCodeInput = false,
                )

                var usedCachedConnect = false
                var connectEp = latestConnectEndpoint.get()?.also { usedCachedConnect = true }
                    ?: AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 6_000L)
                if (connectEp == null) {
                    val msg = "配对成功，但未发现无线调试连接端口。请保持无线调试开启，返回 Vibex 点击「启动」。"
                    setStatusMessage(msg)
                    pairingActive.set(false)
                    WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = false)
                    PhoneRpcDispatcher.emitReadinessChanged()
                    return@launch
                }
                latestConnectEndpoint.set(connectEp)

                var (svc, err) = PrivilegeBridge.bootstrapViaWirelessAdb(app, connectEp, forceWirelessAdb = true)
                if (svc == null && usedCachedConnect) {
                    Log.i(TAG, "Cached connect endpoint :${connectEp.port} failed ($err); refreshing via mDNS")
                    latestConnectEndpoint.set(null)
                    val refreshedConnect = AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 6_000L)
                    if (refreshedConnect != null && refreshedConnect.port != connectEp.port) {
                        connectEp = refreshedConnect
                        latestConnectEndpoint.set(refreshedConnect)
                        val retry = PrivilegeBridge.bootstrapViaWirelessAdb(app, refreshedConnect, forceWirelessAdb = true)
                        svc = retry.first
                        err = retry.second
                    }
                }

                if (svc != null) {
                    pairingActive.set(false)
                    setStatusMessage(null)
                    WirelessAdbPairingService.notifyReadyAndStop(app)
                } else {
                    val msg = "配对成功，但服务启动失败：${err ?: "unknown error"}"
                    Log.w(TAG, msg)
                    pairingActive.set(false)
                    setStatusMessage(msg)
                    WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = false)
                }
                PhoneRpcDispatcher.emitReadinessChanged()
            } finally {
                onComplete?.invoke()
            }
        }
    }

    internal fun parsePairingInput(raw: String): Pair<Int?, String>? {
        val trimmed = raw.trim()
        val parts = trimmed.split(Regex("[:\\s]+")).filter { it.isNotEmpty() }
        if (parts.size == 2) {
            val port = parts[0].toIntOrNull()
            val code = parts[1].filter { it.isDigit() }
            if (port != null && port in 1..65535 && code.length == 6) {
                return port to code
            }
        }
        val digits = trimmed.filter { it.isDigit() }
        if (digits.length == 6) {
            return null to digits
        }
        return null
    }

    fun openDeveloperOptions(context: Context) {
        val candidates = listOf(
            Intent(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS),
            Intent(Settings.ACTION_DEVICE_INFO_SETTINGS),
            Intent(Settings.ACTION_SETTINGS),
        )
        for (intent in candidates) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            try {
                context.startActivity(intent)
                return
            } catch (_: Throwable) {
            }
        }
    }
}
