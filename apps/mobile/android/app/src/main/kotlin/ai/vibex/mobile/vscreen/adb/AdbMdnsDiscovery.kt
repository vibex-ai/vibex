package ai.vibex.mobile.vscreen.adb

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.util.Log
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull
import java.net.Inet4Address
import java.net.InetAddress
import java.net.NetworkInterface
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Discovers local Android Wireless Debugging mDNS services (`_adb-tls-pairing._tcp.`
 * and `_adb-tls-connect._tcp.`) strictly filtered to this device's own network interfaces.
 */
object AdbMdnsDiscovery {
    private const val TAG = "VibexAdbMdns"

    const val SERVICE_PAIRING = "_adb-tls-pairing._tcp."
    const val SERVICE_CONNECT = "_adb-tls-connect._tcp."

    // Shared daemon executor that is never shut down, preventing NsdManager's
    // ServiceHandler from throwing RejectedExecutionException on trailing callbacks
    // after unregisterServiceInfoCallback / stopServiceDiscovery.
    private val callbackExecutor = Executors.newCachedThreadPool { runnable ->
        Thread(runnable, "vibex-nsd-cb").apply { isDaemon = true }
    }

    data class Endpoint(
        val host: String,
        val port: Int,
        val serviceName: String,
        val serviceType: String,
    )

    interface DiscoveryHandle {
        fun stop()
    }

    suspend fun discoverOnce(
        context: Context,
        serviceType: String,
        timeoutMs: Long = 6_000L,
    ): Endpoint? {
        val result = CompletableDeferred<Endpoint?>()
        val handle = startContinuous(
            context = context,
            serviceType = serviceType,
            onFound = { endpoint ->
                if (!result.isCompleted) {
                    result.complete(endpoint)
                }
            },
            onLost = {},
        )
        return try {
            withTimeoutOrNull(timeoutMs) { result.await() }
        } finally {
            handle.stop()
        }
    }

    fun startContinuous(
        context: Context,
        serviceType: String,
        onFound: (Endpoint) -> Unit,
        onLost: (String) -> Unit,
    ): DiscoveryHandle {
        val app = context.applicationContext
        val nsd = app.getSystemService(Context.NSD_SERVICE) as? NsdManager
            ?: return object : DiscoveryHandle {
                override fun stop() {}
            }

        val multicastLock = try {
            val wifi = app.getSystemService(Context.WIFI_SERVICE) as? WifiManager
            wifi?.createMulticastLock("vibex-adb-mdns")?.apply {
                setReferenceCounted(false)
                acquire()
            }
        } catch (t: Throwable) {
            Log.d(TAG, "MulticastLock unavailable: ${t.message}")
            null
        }

        val stopped = AtomicBoolean(false)
        val activeApi34Callbacks = ConcurrentHashMap<String, NsdManager.ServiceInfoCallback>()

        val discoveryListener = object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(type: String?, errorCode: Int) {
                Log.w(TAG, "NSD startDiscoveryFailed type=$type code=$errorCode")
            }

            override fun onStopDiscoveryFailed(type: String?, errorCode: Int) {
                Log.w(TAG, "NSD stopDiscoveryFailed type=$type code=$errorCode")
            }

            override fun onDiscoveryStarted(type: String?) {
                Log.d(TAG, "NSD discovery started for $type")
            }

            override fun onDiscoveryStopped(type: String?) {
                Log.d(TAG, "NSD discovery stopped for $type")
            }

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                if (stopped.get()) return
                val name = serviceInfo.serviceName ?: return
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                    // Android reuses the same service name when the pairing dialog is reopened
                    // on a new port; replace any existing callback cleanly.
                    activeApi34Callbacks.remove(name)?.let { oldCb ->
                        try {
                            nsd.unregisterServiceInfoCallback(oldCb)
                        } catch (_: Throwable) {
                        }
                    }
                    lateinit var cb: NsdManager.ServiceInfoCallback
                    cb = object : NsdManager.ServiceInfoCallback {
                        override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {
                            activeApi34Callbacks.remove(name, cb)
                            Log.w(TAG, "ServiceInfoCallback registration failed for $name code=$errorCode")
                        }

                        override fun onServiceUpdated(info: NsdServiceInfo) {
                            if (stopped.get()) return
                            val ep = extractLocalEndpoint(info, serviceType)
                            if (ep != null) {
                                Log.i(TAG, "Resolved local $serviceType: ${ep.host}:${ep.port} (${ep.serviceName})")
                                onFound(ep)
                            }
                        }

                        override fun onServiceLost() {
                            activeApi34Callbacks.remove(name, cb)
                            try {
                                nsd.unregisterServiceInfoCallback(cb)
                            } catch (_: Throwable) {
                            }
                            if (!stopped.get()) {
                                onLost(name)
                            }
                        }

                        override fun onServiceInfoCallbackUnregistered() {
                            activeApi34Callbacks.remove(name, cb)
                        }
                    }
                    activeApi34Callbacks[name] = cb
                    try {
                        nsd.registerServiceInfoCallback(serviceInfo, callbackExecutor, cb)
                    } catch (t: Throwable) {
                        activeApi34Callbacks.remove(name, cb)
                        Log.w(TAG, "registerServiceInfoCallback failed for $name", t)
                    }
                } else {
                    @Suppress("DEPRECATION")
                    try {
                        nsd.resolveService(
                            serviceInfo,
                            object : NsdManager.ResolveListener {
                                override fun onResolveFailed(info: NsdServiceInfo?, errorCode: Int) {
                                    Log.d(TAG, "resolveService failed name=${info?.serviceName} code=$errorCode")
                                }

                                override fun onServiceResolved(info: NsdServiceInfo) {
                                    if (stopped.get()) return
                                    val ep = extractLocalEndpoint(info, serviceType)
                                    if (ep != null) {
                                        Log.i(TAG, "Resolved local $serviceType: ${ep.host}:${ep.port} (${ep.serviceName})")
                                        onFound(ep)
                                    }
                                }
                            },
                        )
                    } catch (t: Throwable) {
                        Log.w(TAG, "resolveService threw for $name", t)
                    }
                }
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                val name = serviceInfo.serviceName ?: return
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                    activeApi34Callbacks.remove(name)?.let { cb ->
                        try {
                            nsd.unregisterServiceInfoCallback(cb)
                        } catch (_: Throwable) {
                        }
                    }
                }
                if (!stopped.get()) {
                    onLost(name)
                }
            }
        }

        try {
            nsd.discoverServices(serviceType, NsdManager.PROTOCOL_DNS_SD, discoveryListener)
        } catch (t: Throwable) {
            Log.e(TAG, "discoverServices failed for $serviceType", t)
        }

        return object : DiscoveryHandle {
            override fun stop() {
                if (!stopped.compareAndSet(false, true)) return
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                    val snapshot = activeApi34Callbacks.values.toList()
                    activeApi34Callbacks.clear()
                    for (cb in snapshot) {
                        try {
                            nsd.unregisterServiceInfoCallback(cb)
                        } catch (_: Throwable) {
                        }
                    }
                }
                try {
                    nsd.stopServiceDiscovery(discoveryListener)
                } catch (_: Throwable) {
                }
                try {
                    if (multicastLock?.isHeld == true) {
                        multicastLock.release()
                    }
                } catch (_: Throwable) {
                }
            }
        }
    }

    private fun extractLocalEndpoint(info: NsdServiceInfo, serviceType: String): Endpoint? {
        val port = info.port
        if (port <= 0 || port > 65535) return null

        val addresses: List<InetAddress> = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            info.hostAddresses
        } else {
            @Suppress("DEPRECATION")
            listOfNotNull(info.host)
        }
        if (addresses.isEmpty()) return null

        val localIps = collectLocalInterfaceIps()
        val matching = addresses.filter { addr ->
            addr.isLoopbackAddress || localIps.contains(normalizeIp(addr))
        }
        if (matching.isEmpty()) {
            // Discovered another Android device on the same Wi-Fi; ignore it.
            return null
        }

        val preferred = matching.firstOrNull { it is Inet4Address } ?: matching.first()
        val host = normalizeIp(preferred)
        return Endpoint(
            host = host,
            port = port,
            serviceName = info.serviceName ?: "adb",
            serviceType = serviceType,
        )
    }

    private fun collectLocalInterfaceIps(): Set<String> {
        val ips = HashSet<String>()
        try {
            val interfaces = NetworkInterface.getNetworkInterfaces() ?: return ips
            while (interfaces.hasMoreElements()) {
                val iface = interfaces.nextElement()
                if (!iface.isUp) continue
                val addrs = iface.inetAddresses
                while (addrs.hasMoreElements()) {
                    ips.add(normalizeIp(addrs.nextElement()))
                }
            }
        } catch (_: Throwable) {
        }
        return ips
    }

    private fun normalizeIp(addr: InetAddress): String {
        val raw = addr.hostAddress ?: return "127.0.0.1"
        val zoneIdx = raw.indexOf('%')
        return if (zoneIdx > 0) raw.substring(0, zoneIdx) else raw
    }
}
