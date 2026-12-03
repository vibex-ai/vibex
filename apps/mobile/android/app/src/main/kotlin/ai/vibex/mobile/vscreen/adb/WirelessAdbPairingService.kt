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
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import com.longbridge.nsh.MainActivity
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Short-lived foreground service that listens for local `_adb-tls-pairing._tcp.`
 * and `_adb-tls-connect._tcp.` mDNS advertisements and presents an always-ready
 * `RemoteInput` notification so the user can enter the 6-digit pairing code without
 * leaving Android's Wireless Debugging dialog (even on OEMs that freeze background
 * processes while the user navigates Settings).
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
                val allowInput = intent.getBooleanExtra(EXTRA_ALLOW_INPUT, true)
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

        // Always expose the RemoteInput action immediately so aggressive OEM background
        // freezers never block the user from entering the 6-digit pairing code.
        val initial = buildNotification(this, DEFAULT_WAIT_TEXT, allowCodeInput = true)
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
                        "已发现配对端口 :${endpoint.port}，请点下方「输入配对码」发送 6 位配对码",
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
        private const val LEGACY_CHANNEL_ID = "vibex_adb_pairing"
        private const val CHANNEL_ID = "vibex_adb_pairing_v2"
        private const val GROUP_KEY = "ai.vibex.mobile.group.ADB_PAIRING"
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
            "在无线调试打开「使用配对码配对设备」后，点下方「输入配对码」发送 6 位配对码"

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
            try {
                nm.deleteNotificationChannel(LEGACY_CHANNEL_ID)
            } catch (_: Throwable) {
            }
            val channel = NotificationChannel(
                CHANNEL_ID,
                "无线调试配对",
                NotificationManager.IMPORTANCE_HIGH,
            ).apply {
                description = "输入 6 位无线调试配对码以激活 Vibex 虚拟副屏"
                setShowBadge(false)
                lockscreenVisibility = Notification.VISIBILITY_PUBLIC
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
                .setContentTitle("Vibex 无线调试配对")
                .setContentText(text)
                .setStyle(Notification.BigTextStyle().bigText(text))
                .setContentIntent(openPending)
                .setCategory(Notification.CATEGORY_MESSAGE)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setGroup(GROUP_KEY)
                .setGroupAlertBehavior(Notification.GROUP_ALERT_ALL)
                .setOngoing(true)
                .setOnlyAlertOnce(true)

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
            }

            if (allowCodeInput) {
                val remoteInput = RemoteInput.Builder(KEY_PAIRING_CODE)
                    .setLabel("输入 6 位配对码（或 端口:配对码）")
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
                val replyActionBuilder = Notification.Action.Builder(
                    null,
                    "输入配对码",
                    replyPending,
                )
                    .addRemoteInput(remoteInput)
                    .setAllowGeneratedReplies(false)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    replyActionBuilder.setSemanticAction(Notification.Action.SEMANTIC_ACTION_REPLY)
                }
                builder.addAction(replyActionBuilder.build())
            }

            builder.addAction(Notification.Action.Builder(null, "取消", cancelPending).build())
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
                .setContentTitle("Vibex 虚拟副屏已就绪")
                .setContentText("内置无线调试服务已激活，点击返回 Vibex。")
                .setContentIntent(openPending)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setGroup(GROUP_KEY)
                .setAutoCancel(true)
                .setOngoing(false)
                .build()
        }
    }
}

/**
 * Receives inline `RemoteInput` pairing code submissions and cancel taps from
 * [WirelessAdbPairingService]'s notification. Uses `goAsync()` so OEM background
 * freezers keep the process awake while mDNS discovery and pairing complete.
 */
class WirelessAdbReplyReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        when (intent?.action) {
            WirelessAdbPairingService.ACTION_SUBMIT_CODE -> {
                val results = RemoteInput.getResultsFromIntent(intent)
                val code = results?.getCharSequence(WirelessAdbPairingService.KEY_PAIRING_CODE)
                    ?.toString()
                    .orEmpty()
                val pendingResult = goAsync()
                val finished = AtomicBoolean(false)
                val finishOnce = {
                    if (finished.compareAndSet(false, true)) {
                        try {
                            pendingResult.finish()
                        } catch (_: Throwable) {
                        }
                    }
                }
                // Release goAsync() well before the 10s BroadcastReceiver ANR window.
                Handler(Looper.getMainLooper()).postDelayed({ finishOnce() }, 8_500L)
                WirelessAdbCoordinator.submitPairingCode(
                    context = context.applicationContext,
                    rawCode = code,
                    onComplete = finishOnce,
                )
            }

            WirelessAdbPairingService.ACTION_CANCEL_PAIRING -> {
                WirelessAdbCoordinator.cancelPairing(context.applicationContext)
            }
        }
    }
}
