package ai.vibex.mobile.capsule

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager
import org.json.JSONObject

/**
 * Persistent user preferences for the global floating status capsule and
 * Quick Settings tile.
 */
object CapsulePrefs {
    private const val PREFS_NAME = "vibex_capsule_prefs"
    private const val KEY_ENABLED = "enabled"
    private const val KEY_AUTO_DOCK = "auto_dock_edge"
    private const val KEY_HIDE_FULLSCREEN = "hide_in_fullscreen"
    private const val KEY_LONG_PRESS_VOICE = "long_press_voice"
    private const val KEY_QUICK_TILE = "quick_tile_enabled"
    private const val KEY_DOCK_SIDE = "dock_side"
    private const val KEY_Y_FRACTION = "y_fraction"

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun isEnabled(context: Context): Boolean = prefs(context).getBoolean(KEY_ENABLED, false)

    fun setEnabled(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_ENABLED, enabled).apply()
    }

    fun isAutoDockEdge(context: Context): Boolean = prefs(context).getBoolean(KEY_AUTO_DOCK, true)

    fun setAutoDockEdge(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_AUTO_DOCK, enabled).apply()
    }

    fun isHideInFullscreen(context: Context): Boolean =
        prefs(context).getBoolean(KEY_HIDE_FULLSCREEN, false)

    fun setHideInFullscreen(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_HIDE_FULLSCREEN, enabled).apply()
    }

    fun isLongPressVoice(context: Context): Boolean =
        prefs(context).getBoolean(KEY_LONG_PRESS_VOICE, true)

    fun setLongPressVoice(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_LONG_PRESS_VOICE, enabled).apply()
    }

    fun isQuickTileEnabled(context: Context): Boolean =
        prefs(context).getBoolean(KEY_QUICK_TILE, false)

    fun setQuickTileEnabled(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_QUICK_TILE, enabled).apply()
        val app = context.applicationContext
        val component = ComponentName(app, CapsuleTileService::class.java)
        val state = if (enabled) {
            PackageManager.COMPONENT_ENABLED_STATE_ENABLED
        } else {
            PackageManager.COMPONENT_ENABLED_STATE_DISABLED
        }
        try {
            app.packageManager.setComponentEnabledSetting(
                component,
                state,
                PackageManager.DONT_KILL_APP,
            )
        } catch (_: Throwable) {
        }
        if (enabled) {
            CapsuleTileService.requestTileUpdate(app)
        }
    }

    fun isDockedRight(context: Context): Boolean =
        prefs(context).getString(KEY_DOCK_SIDE, "right") != "left"

    fun setDockedRight(context: Context, right: Boolean) {
        prefs(context).edit().putString(KEY_DOCK_SIDE, if (right) "right" else "left").apply()
    }

    fun getYFraction(context: Context): Float =
        prefs(context).getFloat(KEY_Y_FRACTION, 0.42f).coerceIn(0.10f, 0.86f)

    fun setYFraction(context: Context, fraction: Float) {
        prefs(context).edit().putFloat(KEY_Y_FRACTION, fraction.coerceIn(0.10f, 0.86f)).apply()
    }

    fun writeToStatusJson(context: Context, target: JSONObject) {
        target.put("capsule_enabled", isEnabled(context))
        target.put("capsule_auto_dock", isAutoDockEdge(context))
        target.put("capsule_hide_fullscreen", isHideInFullscreen(context))
        target.put("capsule_long_press_voice", isLongPressVoice(context))
        target.put("capsule_tile_enabled", isQuickTileEnabled(context))
    }
}
