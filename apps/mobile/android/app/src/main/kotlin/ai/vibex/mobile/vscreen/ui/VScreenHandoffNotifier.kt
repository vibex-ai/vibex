package ai.vibex.mobile.vscreen.ui

import ai.vibex.mobile.vscreen.core.VScreenEngine
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Manages the high-priority handoff notification posted whenever an app is
 * handed off to the user (explicit `phone_handoff(to_user)` or main-screen
 * spillover), giving the user a 1-tap "已完成，交还 AI" return action.
 */
object VScreenHandoffNotifier {
    private const val TAG = "VibexHandoffNotifier"
    private const val CHANNEL_ID = "vibex_vscreen_handoff_v1"
    private const val NOTIF_ID = 9312
    private const val NOTIF_GROUP = "vibex_vscreen_handoff_group"

    internal const val ACTION_RETURN_TO_AI = "ai.vibex.mobile.action.HANDOFF_RETURN_TO_AI"
    internal const val ACTION_STOP_AI = "ai.vibex.mobile.action.HANDOFF_STOP_AI"

    fun show(context: Context, appLabel: String, reason: String, movedToMain: Boolean) {
        val app = context.applicationContext
        val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Vibex 人工接管与交还",
                NotificationManager.IMPORTANCE_HIGH,
            ).apply {
                description = "AI 暂停并等待你在手机上完成验证或操作后一键交还"
                lockscreenVisibility = Notification.VISIBILITY_PUBLIC
            }
            nm.createNotificationChannel(channel)
        }

        val returnIntent = Intent(app, VScreenHandoffReceiver::class.java).apply {
            action = ACTION_RETURN_TO_AI
        }
        val returnPi = PendingIntent.getBroadcast(
            app,
            93120,
            returnIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val stopIntent = Intent(app, VScreenHandoffReceiver::class.java).apply {
            action = ACTION_STOP_AI
        }
        val stopPi = PendingIntent.getBroadcast(
            app,
            93121,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val subtitle = buildString {
            append(reason.ifBlank { "需要你手动完成当前步骤" })
            if (movedToMain) {
                append(" · 已移至主屏，完成后点「交还 AI」")
            } else {
                append(" · 完成后点「交还 AI」继续")
            }
        }

        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(app, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(app)
        }

        val notif = builder
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle("请手动操作「$appLabel」")
            .setContentText(subtitle)
            .setStyle(Notification.BigTextStyle().bigText(subtitle))
            .setGroup(NOTIF_GROUP)
            .setOngoing(true)
            .setOnlyAlertOnce(false)
            .addAction(
                Notification.Action.Builder(
                    null,
                    "已完成，交还 AI",
                    returnPi,
                ).build(),
            )
            .addAction(
                Notification.Action.Builder(
                    null,
                    "停止 AI",
                    stopPi,
                ).build(),
            )
            .build()

        try {
            nm.notify(NOTIF_ID, notif)
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to post handoff notification", t)
        }
    }

    fun cancel(context: Context) {
        val nm = context.applicationContext.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
            ?: return
        try {
            nm.cancel(NOTIF_ID)
        } catch (_: Throwable) {
        }
    }
}

/**
 * Handles notification actions for returning control to AI or hard-stopping AI.
 * Uses `goAsync()` so the task transfer completes reliably even if the app was
 * backgrounded or frozen by aggressive OEM power management.
 */
class VScreenHandoffReceiver : BroadcastReceiver() {
    companion object {
        private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    }

    override fun onReceive(context: Context, intent: Intent) {
        val app = context.applicationContext
        when (intent.action) {
            VScreenHandoffNotifier.ACTION_RETURN_TO_AI -> {
                val pending = goAsync()
                scope.launch {
                    try {
                        withTimeoutOrNull(8_500L) {
                            VScreenEngine.handoff(
                                context = app,
                                direction = "from_user",
                                reason = "user_returned_from_notification",
                                moveToMain = false,
                            )
                        }
                    } finally {
                        VScreenHandoffNotifier.cancel(app)
                        pending.finish()
                    }
                }
            }

            VScreenHandoffNotifier.ACTION_STOP_AI -> {
                VScreenEngine.userStop("handoff_notification_stop")
                VScreenHandoffNotifier.cancel(app)
            }
        }
    }
}
