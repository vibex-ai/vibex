package ai.vibex.mobile.live

import ai.vibex.mobile.NativeHost
import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import org.json.JSONObject
import java.util.Locale

/** Next action for fulfilling base OS notification permission on Android. */
internal enum class NotificationPermissionAction {
    ALREADY_GRANTED,
    REQUEST_RUNTIME_DIALOG,
    OPEN_SYSTEM_SETTINGS,
}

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
    private const val PREFS_NAME = "vibex_live_prefs"
    private const val KEY_NOTIF_PERMISSION_ASKED = "notif_permission_asked"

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
    fun isBatteryUnrestricted(context: Context): Boolean {
        val app = context.applicationContext
        val pm = app.getSystemService(PowerManager::class.java) ?: return true
        return runCatching { pm.isIgnoringBatteryOptimizations(app.packageName) }.getOrDefault(false)
    }

    @JvmStatic
    fun buildSystemStatusJson(context: Context): String {
        val env = detect()
        return JSONObject()
            .put("sdkInt", env.sdkInt)
            .put("supportsPromoted", env.supportsPromotedLiveUpdates)
            .put("notificationsGranted", canPostNotifications(context))
            .put("promotedGranted", canPostPromotedNotifications(context))
            .put("batteryUnrestricted", isBatteryUnrestricted(context))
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

    internal fun decideNotificationPermissionAction(
        sdkInt: Int,
        notificationsGranted: Boolean,
        hasAskedBefore: Boolean,
        shouldShowRationale: Boolean,
    ): NotificationPermissionAction {
        if (notificationsGranted) {
            return NotificationPermissionAction.ALREADY_GRANTED
        }
        if (sdkInt < 33) {
            return NotificationPermissionAction.OPEN_SYSTEM_SETTINGS
        }
        return if (!hasAskedBefore || shouldShowRationale) {
            NotificationPermissionAction.REQUEST_RUNTIME_DIALOG
        } else {
            NotificationPermissionAction.OPEN_SYSTEM_SETTINGS
        }
    }

    /**
     * Requests Android 13+ runtime `POST_NOTIFICATIONS` in place when possible,
     * falling back to system app notification settings when permanently denied
     * or disabled on Android 12 and below.
     */
    @JvmStatic
    fun requestNotificationPermission(activity: Activity, requestCode: Int) {
        val granted = canPostNotifications(activity)
        val prefs = activity.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val hasAskedBefore = prefs.getBoolean(KEY_NOTIF_PERMISSION_ASKED, false)
        val shouldShowRationale = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            activity.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            false
        }
        when (decideNotificationPermissionAction(
            sdkInt = Build.VERSION.SDK_INT,
            notificationsGranted = granted,
            hasAskedBefore = hasAskedBefore,
            shouldShowRationale = shouldShowRationale,
        )) {
            NotificationPermissionAction.ALREADY_GRANTED -> reportSystemStatus(activity)
            NotificationPermissionAction.REQUEST_RUNTIME_DIALOG -> {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    prefs.edit().putBoolean(KEY_NOTIF_PERMISSION_ASKED, true).apply()
                    activity.requestPermissions(
                        arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                        requestCode,
                    )
                } else {
                    openAppNotificationSettings(activity)
                }
            }
            NotificationPermissionAction.OPEN_SYSTEM_SETTINGS -> {
                openAppNotificationSettings(activity)
            }
        }
    }

    /** Opens standard Android app notification settings with App Info fallback. */
    @JvmStatic
    fun openAppNotificationSettings(context: Context) {
        val candidates = listOf(
            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
            },
            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
                data = Uri.fromParts("package", context.packageName, null)
            },
        )
        for (intent in candidates) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            if (runCatching { context.startActivity(intent) }.isSuccess) {
                return
            }
        }
    }

    /**
     * Activity-aware entry point: when base OS notifications are still disabled,
     * asks for `POST_NOTIFICATIONS` first so the user gets a 1-tap prompt before
     * being sent into system promotion settings.
     */
    @JvmStatic
    fun openPromotionSettings(activity: Activity, requestCode: Int) {
        if (!canPostNotifications(activity)) {
            requestNotificationPermission(activity, requestCode)
            return
        }
        openPromotionSettings(activity as Context)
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

    /** Descriptor for an ordered background-keepalive settings launch attempt. */
    internal data class KeepaliveIntentSpec(
        val action: String? = null,
        val dataUri: String? = null,
        val componentPackage: String? = null,
        val componentClass: String? = null,
    )

    internal fun buildBackgroundKeepalivePlan(
        batteryUnrestricted: Boolean,
        brand: OemLiveBrand,
        packageName: String,
    ): List<KeepaliveIntentSpec> {
        val specs = ArrayList<KeepaliveIntentSpec>(5)
        if (!batteryUnrestricted) {
            // 1-tap system dialog granting Doze / battery optimization exemption.
            specs += KeepaliveIntentSpec(
                action = Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                dataUri = "package:$packageName",
            )
        }
        if (brand != OemLiveBrand.STANDARD) {
            // ColorOS / OxygenOS / realme UI power management page (guarded on newer
            // firmware, so failure cleanly falls through to App Info).
            specs += KeepaliveIntentSpec(
                componentPackage = "com.oplus.battery",
                componentClass = "com.oplus.powermanager.fuelgaue.PowerUsageModelActivity",
            )
            specs += KeepaliveIntentSpec(
                componentPackage = "com.coloros.oppoguardelf",
                componentClass = "com.coloros.powermanager.fuelgaue.PowerUsageModelActivity",
            )
        }
        specs += KeepaliveIntentSpec(
            action = Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            dataUri = "package:$packageName",
        )
        specs += KeepaliveIntentSpec(
            action = Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS,
        )
        return specs
    }

    /**
     * Requests unrestricted background execution (ignoring battery optimization)
     * or opens the OEM/system App Details power-management page so background
     * Live Updates are not frozen by OEM tombstoning (e.g. ColorOS Hans).
     */
    @SuppressLint("BatteryLife")
    @JvmStatic
    fun openBackgroundKeepaliveSettings(context: Context) {
        val env = detect()
        val unrestricted = isBatteryUnrestricted(context)
        val appInfo = context.applicationInfo
        val appLabel = runCatching {
            context.packageManager.getApplicationLabel(appInfo).toString().ifBlank { "Vibex" }
        }.getOrDefault("Vibex")
        val specs = buildBackgroundKeepalivePlan(
            batteryUnrestricted = unrestricted,
            brand = env.brand,
            packageName = context.packageName,
        )
        for (spec in specs) {
            val intent = Intent().apply {
                if (spec.action != null) {
                    action = spec.action
                }
                if (spec.dataUri != null) {
                    data = Uri.parse(spec.dataUri)
                }
                if (spec.componentPackage != null && spec.componentClass != null) {
                    component = ComponentName(spec.componentPackage, spec.componentClass)
                    putExtra("pkg_name", context.packageName)
                    putExtra("package_name", context.packageName)
                    putExtra("app_name", appLabel)
                    putExtra("label", appLabel)
                    putExtra("uid", appInfo.uid)
                }
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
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
