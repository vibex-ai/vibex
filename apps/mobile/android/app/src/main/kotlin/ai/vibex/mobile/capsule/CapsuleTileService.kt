package ai.vibex.mobile.capsule

import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService

/**
 * Android Quick Settings tile that toggles Vibex's global status capsule
 * on and off without opening the app.
 */
class CapsuleTileService : TileService() {
    companion object {
        fun requestTileUpdate(context: Context) {
            try {
                requestListeningState(
                    context.applicationContext,
                    ComponentName(context.applicationContext, CapsuleTileService::class.java),
                )
            } catch (_: Throwable) {
            }
        }
    }

    override fun onStartListening() {
        super.onStartListening()
        refreshTile()
    }

    override fun onClick() {
        super.onClick()
        val app = applicationContext
        val currentlyEnabled = CapsulePrefs.isEnabled(app)
        if (currentlyEnabled) {
            CapsulePrefs.setEnabled(app, false)
            CapsuleOverlayController.hide(app)
            refreshTile()
            return
        }

        if (!CapsuleOverlayController.canRenderOverlay(app)) {
            val intent = CapsuleOverlayController.overlayPermissionIntent(app)
            openIntentAndCollapse(intent)
            refreshTile()
            return
        }

        CapsulePrefs.setEnabled(app, true)
        CapsuleOverlayController.syncVisibility(app)
        refreshTile()
    }

    private fun refreshTile() {
        val tile = qsTile ?: return
        val app = applicationContext
        val enabled = CapsulePrefs.isEnabled(app) && CapsuleOverlayController.canRenderOverlay(app)
        val status = CapsuleStatus.snapshot()
        tile.label = "Vibex"
        tile.state = if (enabled) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            tile.subtitle = when {
                !enabled -> "Off"
                status.state == CapsuleStatus.State.APPROVAL_NEEDED -> "Approval needed"
                status.state == CapsuleStatus.State.QUESTION_NEEDED -> "Question waiting"
                status.state == CapsuleStatus.State.RUNNING -> status.summary.ifEmpty { "Running" }
                status.state == CapsuleStatus.State.FAILED -> "Failed"
                else -> "Active"
            }
        }
        tile.updateTile()
    }

    @Suppress("DEPRECATION")
    private fun openIntentAndCollapse(intent: Intent) {
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val pending = PendingIntent.getActivity(
                this,
                2001,
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            startActivityAndCollapse(pending)
        } else {
            startActivityAndCollapse(intent)
        }
    }
}
