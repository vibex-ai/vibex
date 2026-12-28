package ai.vibex.mobile.live

import ai.vibex.mobile.NativeHost
import android.Manifest
import android.annotation.SuppressLint
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import org.json.JSONObject
import java.util.Locale

/** Device ROM family relevant to Android 16 Promoted Live Updates / Fluid Cloud. */
enum class OemLiveBrand(val wireValue: String) {
    COLOR_OS("color_os"),
    OXYGEN_OS("oxygen_os"),
    REALME_UI("realme_ui"),
    STANDARD("standard"),
}

/** Snapshot of device OS and OEM Live Updates capabilities. */
data class OemLiveEnvironment(
    val brand: OemLiveBrand,
    val majorVersion: Int?,
    val rawRomVersion: String?,
    val sdkInt: Int,
) {
    val isOplusFamily: Boolean
        get() = brand != OemLiveBrand.STANDARD

    val supportsPromotedLiveUpdates: Boolean
        get() = sdkInt >= 36

    val supportsNativeFluidCloud: Boolean
        get() = isOplusFamily && supportsPromotedLiveUpdates

    val isLegacyOplus: Boolean
        get() = isOplusFamily && !supportsPromotedLiveUpdates

    fun romBadgeLabel(): String {
        if (!isOplusFamily) return ""
        val suffix = majorVersion?.let { " $it" }.orEmpty()
        val romName = when (brand) {
            OemLiveBrand.COLOR_OS -> "ColorOS$suffix"
            OemLiveBrand.OXYGEN_OS -> "OxygenOS$suffix"
            OemLiveBrand.REALME_UI -> "realme UI$suffix"
            OemLiveBrand.STANDARD -> return ""
        }
        return if (isLegacyOplus) {
            val androidVer = androidVersionForSdk(sdkInt)
            if (androidVer != null) "$romName · Android $androidVer" else romName
        } else {
            romName
        }
    }
}

/**
 * Detects Android 16 Promoted Live Updates support, checks permissions,
 * reports system capability status to Rust, and opens the appropriate
 * system authorization screen with OEM-aware fallbacks.
 */
object LiveActivityPlatform {
    private val MAJOR_VERSION_REGEX = Regex("""(\d+)""")

    @JvmStatic
    fun detect(): OemLiveEnvironment = detectEnvironment(
        manufacturer = Build.MANUFACTURER.orEmpty(),
        brand = Build.BRAND.orEmpty(),
        display = Build.DISPLAY.orEmpty(),
        oplusRomProp = readSystemProperty("ro.build.version.oplusrom"),
        oxygenProp = readSystemProperty("ro.oxygen.version"),
        realmeProp = readSystemProperty("ro.build.version.realmeui"),
        sdkInt = Build.VERSION.SDK_INT,
    )

    internal fun detectEnvironment(
        manufacturer: String,
        brand: String,
        display: String = "",
        oplusRomProp: String? = null,
        oxygenProp: String? = null,
        realmeProp: String? = null,
        sdkInt: Int,
    ): OemLiveEnvironment {
        val m = manufacturer.trim().lowercase(Locale.ROOT)
        val b = brand.trim().lowercase(Locale.ROOT)
        val d = display.trim().lowercase(Locale.ROOT)
        val oplus = oplusRomProp?.trim()?.takeIf { it.isNotEmpty() }
        val oxygen = oxygenProp?.trim()?.takeIf { it.isNotEmpty() }
        val realme = realmeProp?.trim()?.takeIf { it.isNotEmpty() }

        val isRealme = b == "realme" || m == "realme" || realme != null
        val isOnePlus = b == "oneplus" || m == "oneplus"
        val isOppo = b == "oppo" || m == "oppo" || oplus != null

        val detectedBrand = when {
            isRealme -> OemLiveBrand.REALME_UI
            isOnePlus && (oxygen != null || d.contains("oxygen")) -> OemLiveBrand.OXYGEN_OS
            isOnePlus || isOppo -> OemLiveBrand.COLOR_OS
            else -> OemLiveBrand.STANDARD
        }

        val rawVersion = when (detectedBrand) {
            OemLiveBrand.REALME_UI -> realme ?: oplus
            OemLiveBrand.OXYGEN_OS -> oxygen ?: oplus
            OemLiveBrand.COLOR_OS -> oplus
            OemLiveBrand.STANDARD -> null
        }
        val parsedMajor = parseMajorVersion(rawVersion) ?: inferDefaultOplusMajor(detectedBrand, sdkInt)

        return OemLiveEnvironment(
            brand = detectedBrand,
            majorVersion = parsedMajor,
            rawRomVersion = rawVersion,
            sdkInt = sdkInt,
        )
    }

    internal fun parseMajorVersion(raw: String?): Int? {
        if (raw.isNullOrBlank()) return null
        val num = MAJOR_VERSION_REGEX.find(raw)?.groupValues?.getOrNull(1)?.toIntOrNull() ?: return null
        return num.takeIf { it in 1..99 }
    }

    private fun inferDefaultOplusMajor(brand: OemLiveBrand, sdkInt: Int): Int? = when (brand) {
        OemLiveBrand.COLOR_OS, OemLiveBrand.OXYGEN_OS -> when {
            sdkInt >= 36 -> 16
            sdkInt == 35 -> 15
            sdkInt == 34 -> 14
            sdkInt == 33 -> 13
            else -> null
        }
        OemLiveBrand.REALME_UI -> when {
            sdkInt >= 36 -> 7
            sdkInt == 35 -> 6
            sdkInt == 34 -> 5
            else -> null
        }
        OemLiveBrand.STANDARD -> null
    }

    @JvmStatic
    fun supportsPromotedLiveUpdates(): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA

    @JvmStatic
    fun canPostNotifications(context: Context): Boolean {
        val app = context.applicationContext
        val nm = app.getSystemService(NotificationManager::class.java)
        if (nm != null && !nm.areNotificationsEnabled()) {
            return false
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return app.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
        }
        return true
    }

    @JvmStatic
    fun canPostPromotedNotifications(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.BAKLAVA) return false
        return runCatching {
            context.applicationContext
                .getSystemService(NotificationManager::class.java)
                ?.canPostPromotedNotifications() == true
        }.getOrDefault(false)
    }

    @JvmStatic
    fun buildSystemStatusJson(context: Context): String {
        val env = detect()
        return JSONObject()
            .put("sdkInt", env.sdkInt)
            .put("supportsPromoted", env.supportsPromotedLiveUpdates)
            .put("notificationsGranted", canPostNotifications(context))
            .put("promotedGranted", canPostPromotedNotifications(context))
            .put("oemBrand", env.brand.wireValue)
            .put("romBadge", env.romBadgeLabel())
            .toString()
    }

    @JvmStatic
    fun reportSystemStatus(context: Context) {
        runCatching {
            NativeHost.nativeLiveActivitySystemStatus(buildSystemStatusJson(context))
        }
    }

    /**
     * Opens the system Live Updates / Fluid Cloud authorization page with safe
     * fallbacks down to standard app notification settings.
     */
    @JvmStatic
    fun openPromotionSettings(context: Context) {
        val env = detect()
        val candidates = ArrayList<Intent>()

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA) {
            candidates += Intent(Settings.ACTION_APP_NOTIFICATION_PROMOTION_SETTINGS).apply {
                putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
            }
        }

        if (env.isOplusFamily) {
            candidates += Intent("com.oplus.settings.action.LIVE_ALERTS_SETTINGS").apply {
                putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
            }
            candidates += Intent().setClassName(
                "com.android.settings",
                "com.oplus.settings.feature.accessibility.LiveAlertsSettingsActivity",
            )
            candidates += Intent("com.coloros.settings.action.LIVE_ALERTS_SETTINGS")
        }

        candidates += Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
            putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
        }
        candidates += Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
            data = Uri.fromParts("package", context.packageName, null)
        }

        for (intent in candidates) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            if (runCatching { context.startActivity(intent) }.isSuccess) {
                return
            }
        }
    }

    @SuppressLint("PrivateApi")
    private fun readSystemProperty(key: String): String? = runCatching {
        val cls = Class.forName("android.os.SystemProperties")
        val method = cls.getMethod("get", String::class.java, String::class.java)
        (method.invoke(null, key, "") as? String)?.trim()?.takeIf { it.isNotEmpty() }
    }.getOrNull()
}

private fun androidVersionForSdk(sdkInt: Int): Int? = when (sdkInt) {
    36 -> 16
    35 -> 15
    34 -> 14
    33 -> 13
    32, 31 -> 12
    30 -> 11
    29 -> 10
    28 -> 9
    else -> null
}
