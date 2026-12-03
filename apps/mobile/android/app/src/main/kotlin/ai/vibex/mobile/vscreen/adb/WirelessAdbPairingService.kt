package ai.vibex.mobile.vscreen.adb

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.RemoteInput
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.IBinder
import android.util.Log
import com.longbridge.nsh.MainActivity

/**
 * Short-lived foreground service that listens for local `_adb-tls-pairing._tcp.`
 * and `_adb-tls-connect._tcp.` mDNS advertisements and presents a `RemoteInput`
 * notification so the user can enter the 6-digit pairing code without leaving
 * Android's Wireless Debugging dialog.
 */
class WirelessAdbPairingService : Service() {

    private var pairingDiscovery: AdbMdnsDiscovery.DiscoveryHandle? = null
    private var connectDiscovery: AdbMdnsDiscovery.DiscoveryHandle? = null

    override fun onCreate() {
        super.onCreate()
        ensureChannel(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopDiscovery()
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf()
                return START_NOT_STICKY
            }

            ACTION_UPDATE -> {
                val msg = intent.getStringExtra(EXTRA_MESSAGE) ?: DEFAULT_WAIT_TEXT
                val allowInput = intent.getBooleanExtra(EXTRA_ALLOW_INPUT, false)
                val nm = getSystemService(NotificationManager::class.java)
                nm?.notify(NOTIFICATION_ID, buildNotification(this, msg, allowInput))
                return START_NOT_STICKY
            }

            ACTION_READY -> {
                stopDiscovery()
                stopForeground(STOP_FOREGROUND_REMOVE)
                val nm = getSystemService(NotificationManager::class.java)
                nm?.notify(READY_NOTIFICATION_ID, buildReadyNotification(this))
                stopSelf()
                return START_NOT_STICKY
            }
        }

        val initial = buildNotification(this, DEFAULT_WAIT_TEXT, allowCodeInput = false)
        startForeground(NOTIFICATION_ID, initial)
        startDiscovery()
        return START_NOT_STICKY
    }

    private fun startDiscovery() {
        stopDiscovery()
        pairingDiscovery = AdbMdnsDiscovery.startContinuous(
            context = this,
            serviceType = AdbMdnsDiscovery.SERVICE_PAIRING,
            onFound = { endpoint ->
                WirelessAdbCoordinator.onPairingEndpointFound(endpoint)
                val nm = getSystemService(NotificationManager::class.java)
                nm?.notify(
                    NOTIFICATION_ID,
                    buildNotification(
                        this,
                        "Pairing service detected on :${endpoint.port}. Tap below to enter the 6-digit code.",
                        allowCodeInput = true,
                    ),
                )
            },
            onLost = { name ->
                WirelessAdbCoordinator.onPairingEndpointLost(name)
            },
        )
        connectDiscovery = AdbMdnsDiscovery.startContinuous(
            context = this,
            serviceType = AdbMdnsDiscovery.SERVICE_CONNECT,
            onFound = { endpoint ->
                WirelessAdbCoordinator.onConnectEndpointFound(endpoint)
            },
            onLost = { name ->
                WirelessAdbCoordinator.onConnectEndpointLost(name)
            },
        )
    }

    private fun stopDiscovery() {
        pairingDiscovery?.stop()
        pairingDiscovery = null
        connectDiscovery?.stop()
        connectDiscovery = null
    }

    override fun onDestroy() {
        stopDiscovery()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        private const val TAG = "VibexAdbPairSvc"
        private const val CHANNEL_ID = "vibex_adb_pairing"
        private const val NOTIFICATION_ID = 0x564260
        private const val READY_NOTIFICATION_ID = 0x564261

        const val KEY_PAIRING_CODE = "vibex_adb_pairing_code"
        const val ACTION_SUBMIT_CODE = "ai.vibex.mobile.action.ADB_SUBMIT_CODE"
        const val ACTION_CANCEL_PAIRING = "ai.vibex.mobile.action.ADB_CANCEL_PAIRING"
        private const val ACTION_STOP = "ai.vibex.mobile.action.ADB_PAIR_SVC_STOP"
        private const val ACTION_UPDATE = "ai.vibex.mobile.action.ADB_PAIR_SVC_UPDATE"
        private const val ACTION_READY = "ai.vibex.mobile.action.ADB_PAIR_SVC_READY"
        private const val EXTRA_MESSAGE = "message"
        private const val EXTRA_ALLOW_INPUT = "allow_input"

        private const val DEFAULT_WAIT_TEXT =
            "Open Developer Options → Wireless debugging → Pair device with pairing code."

        fun start(context: Context) {
            val app = context.applicationContext
            val intent = Intent(app, WirelessAdbPairingService::class.java)
            try {
                app.startForegroundService(intent)
            } catch (t: Throwable) {
                Log.w(TAG, "Failed to start WirelessAdbPairingService", t)
            }
        }

        fun stop(context: Context) {
            val app = context.applicationContext
            try {
                app.startService(
                    Intent(app, WirelessAdbPairingService::class.java).setAction(ACTION_STOP),
                )
            } catch (_: Throwable) {
                app.stopService(Intent(app, WirelessAdbPairingService::class.java))
            }
        }

        fun updateNotification(context: Context, message: String, allowCodeInput: Boolean) {
            val app = context.applicationContext
            ensureChannel(app)
            val nm = app.getSystemService(NotificationManager::class.java)
            nm?.notify(NOTIFICATION_ID, buildNotification(app, message, allowCodeInput))
        }

        fun notifyReadyAndStop(context: Context) {
            val app = context.applicationContext
            ensureChannel(app)
            try {
                app.startService(
                    Intent(app, WirelessAdbPairingService::class.java).setAction(ACTION_READY),
                )
            } catch (_: Throwable) {
                val nm = app.getSystemService(NotificationManager::class.java)
                nm?.cancel(NOTIFICATION_ID)
                nm?.notify(READY_NOTIFICATION_ID, buildReadyNotification(app))
            }
        }

        private fun ensureChannel(context: Context) {
            val nm = context.getSystemService(NotificationManager::class.java) ?: return
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Wireless Debugging Pairing",
                NotificationManager.IMPORTANCE_HIGH,
            ).apply {
                description = "Enter the 6-digit Wireless Debugging pairing code for Vibex virtual screen"
                setShowBadge(false)
            }
            nm.createNotificationChannel(channel)
        }

        private fun buildNotification(
            context: Context,
            text: String,
            allowCodeInput: Boolean,
        ): Notification {
            val openIntent = Intent(context, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            val openPending = PendingIntent.getActivity(
                context,
                10,
                openIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )

            val cancelIntent = Intent(context, WirelessAdbReplyReceiver::class.java)
                .setAction(ACTION_CANCEL_PAIRING)
            val cancelPending = PendingIntent.getBroadcast(
                context,
                11,
                cancelIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )

            val builder = Notification.Builder(context, CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
                .setContentTitle("Vibex Wireless Debugging")
                .setContentText(text)
                .setStyle(Notification.BigTextStyle().bigText(text))
                .setContentIntent(openPending)
                .setOngoing(true)
                .setOnlyAlertOnce(!allowCodeInput)

            if (allowCodeInput) {
                val remoteInput = RemoteInput.Builder(KEY_PAIRING_CODE)
                    .setLabel("6-digit pairing code")
                    .build()
                val replyIntent = Intent(context, WirelessAdbReplyReceiver::class.java)
                    .setAction(ACTION_SUBMIT_CODE)
                // RemoteInput PendingIntents MUST be mutable on Android 12+ (API 31+).
                val mutableFlag = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    PendingIntent.FLAG_MUTABLE
                } else {
                    0
                }
                val replyPending = PendingIntent.getBroadcast(
                    context,
                    12,
                    replyIntent,
                    PendingIntent.FLAG_UPDATE_CURRENT or mutableFlag,
                )
                val replyAction = Notification.Action.Builder(
                    null,
                    "Enter pairing code",
                    replyPending,
                ).addRemoteInput(remoteInput).build()
                builder.addAction(replyAction)
            }

            builder.addAction(Notification.Action.Builder(null, "Cancel", cancelPending).build())
            return builder.build()
        }

        private fun buildReadyNotification(context: Context): Notification {
            val openIntent = Intent(context, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            val openPending = PendingIntent.getActivity(
                context,
                13,
                openIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            return Notification.Builder(context, CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_notify_sync)
                .setContentTitle("Vibex virtual screen ready")
                .setContentText("Built-in wireless debugging service is active. Tap to return to Vibex.")
                .setContentIntent(openPending)
                .setAutoCancel(true)
                .setOngoing(false)
                .build()
        }
    }
}

/**
 * Receives inline `RemoteInput` pairing code submissions and cancel taps from
 * [WirelessAdbPairingService]'s notification.
 */
class WirelessAdbReplyReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        when (intent?.action) {
            WirelessAdbPairingService.ACTION_SUBMIT_CODE -> {
                val results = RemoteInput.getResultsFromIntent(intent)
                val code = results?.getCharSequence(WirelessAdbPairingService.KEY_PAIRING_CODE)
                    ?.toString()
                    .orEmpty()
                WirelessAdbCoordinator.submitPairingCode(context.applicationContext, code)
            }

            WirelessAdbPairingService.ACTION_CANCEL_PAIRING -> {
                WirelessAdbCoordinator.cancelPairing(context.applicationContext)
            }
        }
    }
}
