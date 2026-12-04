package ai.vibex.mobile.vscreen.adb

import ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher
import ai.vibex.mobile.vscreen.priv.PrivilegeBridge
import android.content.Context
import android.content.Intent
import android.provider.Settings
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/**
 * Coordinates the built-in Wireless Debugging self-pairing and local `app_process`
 * service bootstrap flow (zero external manager apps required).
 */
object WirelessAdbCoordinator {
    private const val TAG = "VibexWirelessAdb"

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val pairingActive = AtomicBoolean(false)
    private val statusMessage = AtomicReference<String?>(null)
    private val latestPairingEndpoint = AtomicReference<AdbMdnsDiscovery.Endpoint?>(null)
    private val latestConnectEndpoint = AtomicReference<AdbMdnsDiscovery.Endpoint?>(null)

    fun isPairingActive(): Boolean = pairingActive.get()

    fun currentStatusMessage(): String? = statusMessage.get()

    fun currentPairingEndpoint(): AdbMdnsDiscovery.Endpoint? = latestPairingEndpoint.get()

    fun currentConnectEndpoint(): AdbMdnsDiscovery.Endpoint? = latestConnectEndpoint.get()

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
     * Attempts to attach to an already-running shell daemon, or connect directly to
     * `_adb-tls-connect._tcp.` when the device is already paired.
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

            // 2. Discover local _adb-tls-connect._tcp.
            var usedCachedEndpoint = false
            var endpoint = latestConnectEndpoint.get()?.also { usedCachedEndpoint = true }
                ?: AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 4_000L)
            if (endpoint == null) {
                setStatusMessage("Wireless debugging is off. Enable it in Developer Options, then tap Start.")
                if (openSettingsIfMissing) {
                    openDeveloperOptions(app)
                }
                return@launch
            }
            latestConnectEndpoint.set(endpoint)

            // 3. Bootstrap VScreenShellMain via mutual TLS ADB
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
