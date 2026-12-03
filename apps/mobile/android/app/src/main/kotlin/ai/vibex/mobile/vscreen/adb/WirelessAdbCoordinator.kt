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
            val rebound = PrivilegeBridge.tryRebindRunningDaemon(app)
            if (rebound != null) {
                setStatusMessage(null)
                PhoneRpcDispatcher.emitReadinessChanged()
                return@launch
            }

            // 2. Discover local _adb-tls-connect._tcp.
            val endpoint = latestConnectEndpoint.get()
                ?: AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 4_000L)
            if (endpoint == null) {
                setStatusMessage("Wireless debugging is off. Enable it in Developer Options, then tap Start service.")
                if (openSettingsIfMissing) {
                    openDeveloperOptions(app)
                }
                return@launch
            }
            latestConnectEndpoint.set(endpoint)

            // 3. Bootstrap VScreenShellMain via mutual TLS ADB
            val result = PrivilegeBridge.bootstrapViaWirelessAdb(app, endpoint)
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
                    setStatusMessage("Pairing expired or revoked. Tap Pair to re-pair with a 6-digit code.")
                } else {
                    setStatusMessage(err)
                }
            }
            PhoneRpcDispatcher.emitReadinessChanged()
        }
    }

    /**
     * Called when the user submits the 6-digit pairing code from the notification's
     * inline `RemoteInput` action.
     */
    fun submitPairingCode(context: Context, rawCode: String) {
        val app = context.applicationContext
        val code = rawCode.filter { it.isDigit() }
        if (code.length != 6) {
            val msg = "Please enter the 6-digit pairing code"
            setStatusMessage(msg)
            WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = true)
            return
        }

        scope.launch {
            val endpoint = latestPairingEndpoint.get()
                ?: AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_PAIRING, 3_000L)
            if (endpoint == null) {
                val msg = "Pairing dialog closed or not detected. Re-open \"Pair device with pairing code\"."
                setStatusMessage(msg)
                WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = false)
                return@launch
            }

            setStatusMessage("Pairing with :${endpoint.port}...")
            WirelessAdbPairingService.updateNotification(app, "Pairing with local wireless debugging...", allowCodeInput = false)

            val pairResult = AdbPairingClient.pair(app, endpoint.host, endpoint.port, code)
            if (!pairResult.ok) {
                val msg = "Pairing failed: ${pairResult.message}"
                Log.w(TAG, msg)
                setStatusMessage(msg)
                WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = true)
                return@launch
            }

            setStatusMessage("Paired! Starting virtual-screen service...")
            WirelessAdbPairingService.updateNotification(app, "Paired! Starting virtual-screen service...", allowCodeInput = false)

            val connectEp = latestConnectEndpoint.get()
                ?: AdbMdnsDiscovery.discoverOnce(app, AdbMdnsDiscovery.SERVICE_CONNECT, 5_000L)
            if (connectEp == null) {
                val msg = "Paired successfully, but wireless debugging connect port was not found. Keep Wireless debugging on and tap Start service."
                setStatusMessage(msg)
                pairingActive.set(false)
                WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = false)
                PhoneRpcDispatcher.emitReadinessChanged()
                return@launch
            }
            latestConnectEndpoint.set(connectEp)

            val (svc, err) = PrivilegeBridge.bootstrapViaWirelessAdb(app, connectEp)
            if (svc != null) {
                pairingActive.set(false)
                setStatusMessage(null)
                WirelessAdbPairingService.notifyReadyAndStop(app)
            } else {
                val msg = "Paired, but service startup failed: ${err ?: "unknown error"}"
                Log.w(TAG, msg)
                pairingActive.set(false)
                setStatusMessage(msg)
                WirelessAdbPairingService.updateNotification(app, msg, allowCodeInput = false)
            }
            PhoneRpcDispatcher.emitReadinessChanged()
        }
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
