package ai.vibex.mobile.live

import ai.vibex.mobile.NativeHost
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Handles quick action buttons ("Allow once", "Deny", "Got it") tapped on
 * Vibex's Android Live Update / lock-screen notifications.
 */
class LiveActivityActionReceiver : BroadcastReceiver() {

    companion object {
        const val ACTION_ALLOW_ONCE = "ai.vibex.mobile.action.LIVE_ALLOW_ONCE"
        const val ACTION_DENY = "ai.vibex.mobile.action.LIVE_DENY"
        const val ACTION_DISMISS = "ai.vibex.mobile.action.LIVE_DISMISS"

        const val EXTRA_SESSION_ID = "session_id"
        const val EXTRA_REQUEST_ID = "request_id"
        const val EXTRA_PROVIDER_OPTION_ID = "provider_option_id"
        const val EXTRA_LEAD_KEY = "lead_key"
    }

    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            ACTION_ALLOW_ONCE, ACTION_DENY -> {
                val sessionId = intent.getStringExtra(EXTRA_SESSION_ID).orEmpty()
                val requestId = intent.getStringExtra(EXTRA_REQUEST_ID).orEmpty()
                val providerOptionId = intent.getStringExtra(EXTRA_PROVIDER_OPTION_ID).orEmpty()
                val approve = intent.action == ACTION_ALLOW_ONCE
                if (sessionId.isNotBlank() && requestId.isNotBlank()) {
                    AgentNotificationController.cancelForSession(sessionId)
                    runCatching {
                        NativeHost.nativeLiveActivityPermissionAction(
                            sessionId,
                            requestId,
                            providerOptionId,
                            approve,
                        )
                    }
                }
            }
            ACTION_DISMISS -> {
                val leadKey = intent.getStringExtra(EXTRA_LEAD_KEY).orEmpty()
                val sessionId = intent.getStringExtra(EXTRA_SESSION_ID).orEmpty()
                if (sessionId.isNotBlank()) {
                    AgentNotificationController.cancelForSession(sessionId)
                }
                if (leadKey.isNotBlank()) {
                    runCatching {
                        NativeHost.nativeLiveActivityDismissed(leadKey)
                    }
                }
                LiveActivityController.cancel()
            }
        }
    }
}
