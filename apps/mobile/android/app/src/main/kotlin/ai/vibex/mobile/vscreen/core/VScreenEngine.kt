package ai.vibex.mobile.vscreen.core

import ai.vibex.mobile.vscreen.IVScreenPrivileged
import ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityRecovery
import ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityService
import ai.vibex.mobile.vscreen.ocr.VScreenOcr
import ai.vibex.mobile.vscreen.adb.AdbKeyStore
import ai.vibex.mobile.vscreen.adb.WirelessAdbCoordinator
import ai.vibex.mobile.vscreen.priv.PrivilegeBridge
import ai.vibex.mobile.vscreen.priv.VScreenPrivilegedService
import ai.vibex.mobile.vscreen.ui.StrongConfirmCoordinator
import ai.vibex.mobile.vscreen.ui.VScreenHandoffNotifier
import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Matrix
import android.graphics.PixelFormat
import android.media.ImageReader
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.PowerManager
import android.os.RemoteException
import android.provider.Settings
import android.util.Log
import android.view.KeyEvent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.util.concurrent.CopyOnWriteArraySet
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.roundToInt

/**
 * Core Android virtual-screen engine running in the app process.
 *
 * Responsibilities:
 * - Owns the [ImageReader] and dedicated drain [HandlerThread] (continuous
 *   `acquireLatestImage` so SurfaceFlinger never stalls; stops cleanly on PARK).
 * - Coordinates privileged operations through [PrivilegeBridge] (`IVScreenPrivileged`).
 * - Maintains the control state machine (`IDLE`, `AI_ACTIVE`, `AI_THINKING`,
 *   `USER_TAKEOVER`, `USER_STOPPED`) with instant [fenceAndCancel] preemption.
 * - Executes upright screenshot capture, accessibility UI tree dump, and 3-tier
 *   text/gesture actions strictly targeting `displayId > 0`.
 */
object VScreenEngine {
    private const val TAG = "VibexVScreenEngine"
    private const val PREFS_NAME = "vibex_phone_control"
    private const val KEY_ENABLED_BY_USER = "enabled_by_user"
    private const val KEY_AUTO_MUTE = "auto_mute"

    enum class ControlState(val wireValue: String) {
        IDLE("idle"),
        AI_ACTIVE("ai_active"),
        AI_THINKING("ai_thinking"),
        USER_TAKEOVER("user_takeover"),
        USER_STOPPED("user_stopped"),
    }

    data class AiIndicator(
        val kind: String, // "tap" | "swipe"
        val x1: Float,
        val y1: Float,
        val x2: Float = x1,
        val y2: Float = y1,
        val timestampMs: Long = System.currentTimeMillis(),
    )

    interface Listener {
        fun onFrameUpdated(bitmap: Bitmap) {}
        fun onStateChanged(state: ControlState, foregroundApp: String?, displayId: Int) {}
        fun onAiIndicator(indicator: AiIndicator) {}
        fun onDisplayClosed(reason: String) {}
    }

    data class ObserveOutput(
        val payloadJson: JSONObject,
        val jpegBytes: ByteArray?,
    )

    data class RpcResult(
        val ok: Boolean,
        val payloadJson: JSONObject? = null,
        val errorCode: String? = null,
        val errorMessage: String? = null,
        val retryable: Boolean = false,
        val jpegBytes: ByteArray? = null,
    )

    private val listeners = CopyOnWriteArraySet<Listener>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val stateRef = AtomicReference(ControlState.IDLE)
    private val latestFrame = AtomicReference<Bitmap?>(null)
    private val frameSeq = AtomicLong(0)
    private val lastFrameAtMs = AtomicLong(0)
    private val currentDisplayId = AtomicInteger(-1)
    private val currentWidth = AtomicInteger(720)
    private val currentHeight = AtomicInteger(1600)
    private val currentDpi = AtomicInteger(320)
    private val currentRotation = AtomicInteger(0)
    private val foregroundPackage = AtomicReference<String?>(null)
    private val foregroundActivity = AtomicReference<String?>(null)
    private val foregroundLabel = AtomicReference<String?>(null)
    private val foregroundUserId = AtomicInteger(0)
    private val selfTestActive = AtomicBoolean(false)
    /// True while the controlled app is sitting on the user's main screen after a
    /// handoff, so returning control has to move it back onto the virtual display.
    private val handedOffToMain = AtomicBoolean(false)
    /// True when the user explicitly seized manual control on the phone (long-press
    /// overlay takeover); remote `from_user` RPCs must never override this lock.
    private val manualTakeoverLocked = AtomicBoolean(false)
    /// True when the current `USER_TAKEOVER` state began from an Agent-requested
    /// `to_user` handoff (e.g. SMS/CAPTCHA) rather than unsolicited user takeover.
    private val agentRequestedHandoff = AtomicBoolean(false)
    /// Last observed top package on the user's main display, used to attribute a
    /// task move to the action that caused it instead of a pre-existing state.
    private val lastMainTopPackage = AtomicReference<String?>(null)

    private var drainThread: HandlerThread? = null
    private var drainHandler: Handler? = null
    private var imageReader: ImageReader? = null
    private var reusableBufferBitmap: Bitmap? = null

    fun addListener(listener: Listener) {
        listeners.add(listener)
    }

    fun removeListener(listener: Listener) {
        listeners.remove(listener)
    }

    fun getControlState(): ControlState = stateRef.get()
    fun getDisplayId(): Int = currentDisplayId.get()
    fun getLatestFrame(): Bitmap? = latestFrame.get()
    fun getForegroundPackage(): String? = foregroundPackage.get()
    fun getForegroundActivity(): String? = foregroundActivity.get()
    fun getForegroundLabel(): String? = foregroundLabel.get()
    fun getForegroundUserId(): Int = foregroundUserId.get()
    fun isHandedOffToMain(): Boolean = handedOffToMain.get()
    fun getDisplaySize(): Pair<Int, Int> = Pair(currentWidth.get(), currentHeight.get())
    fun isSelfTestActive(): Boolean = selfTestActive.get()

    fun getEpoch(): Long = try {
        PrivilegeBridge.currentService()?.epoch ?: 0L
    } catch (_: Throwable) {
        0L
    }

    /**
     * Normalizes either `Surface.ROTATION_*` (`0..3`) or degree values
     * (`0/90/180/270`) into upright rotation degrees (`0/90/180/270`).
     */
    internal fun normalizeRotationDegrees(rawRotation: Int): Int = when (rawRotation) {
        1, 90 -> 90
        2, 180 -> 180
        3, 270 -> 270
        else -> 0
    }

    /**
     * Extracts `[x1, y1, x2, y2]` for a `swipe` action. Accepts the canonical
     * MCP wire keys (`x`, `y`, `x2`, `y2`) as well as legacy (`x1`, `y1`, `x2`, `y2`).
     */
    internal fun parseSwipeCoords(
        x: Double?,
        y: Double?,
        x1: Double?,
        y1: Double?,
        x2: Double?,
        y2: Double?,
    ): FloatArray? {
        val sx = x ?: x1 ?: return null
        val sy = y ?: y1 ?: return null
        val ex = x2 ?: return null
        val ey = y2 ?: return null
        if (sx.isNaN() || sy.isNaN() || ex.isNaN() || ey.isNaN()) return null
        return floatArrayOf(sx.toFloat(), sy.toFloat(), ex.toFloat(), ey.toFloat())
    }

    internal fun parseSwipeCoords(params: JSONObject): FloatArray? {
        fun optFinite(key: String): Double? {
            if (!params.has(key) || params.isNull(key)) return null
            val v = params.optDouble(key, Double.NaN)
            return if (v.isNaN()) null else v
        }
        return parseSwipeCoords(
            x = optFinite("x"),
            y = optFinite("y"),
            x1 = optFinite("x1"),
            y1 = optFinite("y1"),
            x2 = optFinite("x2"),
            y2 = optFinite("y2"),
        )
    }

    /**
     * Extracts `(errorCode, errorMessage)` from `IVScreenPrivileged.launchAppOnDisplayJson`,
     * supporting both `code`/`message` and legacy `error_code`/`error`.
     */
    internal fun parseLaunchError(
        code: String?,
        legacyCode: String?,
        message: String?,
        legacyMessage: String?,
    ): Pair<String, String> {
        val resolvedCode = code?.takeIf { it.isNotBlank() }
            ?: legacyCode?.takeIf { it.isNotBlank() }
            ?: "LAUNCH_FAILED"
        val resolvedMsg = message?.takeIf { it.isNotBlank() }
            ?: legacyMessage?.takeIf { it.isNotBlank() }
            ?: "Failed to launch app"
        return resolvedCode to resolvedMsg
    }

    internal fun parseLaunchError(json: JSONObject): Pair<String, String> = parseLaunchError(
        code = json.optString("code", ""),
        legacyCode = json.optString("error_code", ""),
        message = json.optString("message", ""),
        legacyMessage = json.optString("error", ""),
    )

    /**
     * Whether a remote PC `handoff(direction = "from_user")` RPC is allowed to
     * resume AI control. Manual on-device user takeover or stop can only be
     * released locally by the user on the phone.
     */
    internal fun canRemoteResumeFromUser(
        state: ControlState,
        manualTakeoverLocked: Boolean,
        agentRequestedHandoff: Boolean,
    ): Boolean {
        if (state == ControlState.USER_STOPPED) return false
        if (manualTakeoverLocked) return false
        if (state == ControlState.USER_TAKEOVER && !agentRequestedHandoff) return false
        return true
    }

    /** Returns the smallest positive node ID strictly greater than every existing node ID. */
    internal fun nextNodeIdAfter(existingIds: Iterable<Int>): Int {
        var maxId = 0
        for (id in existingIds) {
            if (id > maxId) maxId = id
        }
        return maxId + 1
    }

    internal fun nextNodeIdAfter(nodes: JSONArray): Int {
        val ids = ArrayList<Int>(nodes.length())
        for (i in 0 until nodes.length()) {
            val obj = nodes.optJSONObject(i) ?: continue
            ids.add(obj.optInt("id", 0))
        }
        return nextNodeIdAfter(ids)
    }

    internal enum class DisplayLiveness {
        ACTIVE,
        LOCAL_INACTIVE,
        PRIVILEGED_MISMATCH,
    }

    internal data class ActionFailureClassification(
        val errorCode: String,
        val errorMessage: String,
        val retryable: Boolean,
        val displayLost: Boolean = false,
    )

    internal fun classifyDisplayLiveness(
        localDisplayId: Int,
        serviceDisplayId: Int,
    ): DisplayLiveness = when {
        localDisplayId <= 0 -> DisplayLiveness.LOCAL_INACTIVE
        serviceDisplayId <= 0 || serviceDisplayId != localDisplayId -> DisplayLiveness.PRIVILEGED_MISMATCH
        else -> DisplayLiveness.ACTIVE
    }

    internal fun isExpectedEpochStale(expectedEpoch: Long, currentEpoch: Long): Boolean =
        expectedEpoch > 0L && currentEpoch > 0L && expectedEpoch != currentEpoch

    internal fun classifyActionFailure(
        action: String,
        controlState: ControlState,
        localDisplayId: Int,
        serviceDisplayId: Int?,
        expectedEpoch: Long,
        currentEpoch: Long?,
    ): ActionFailureClassification {
        if (controlState == ControlState.USER_STOPPED) {
            return ActionFailureClassification(
                errorCode = "USER_STOPPED",
                errorMessage = "Action cancelled because user stopped AI control",
                retryable = false,
            )
        }
        if (controlState == ControlState.USER_TAKEOVER) {
            return ActionFailureClassification(
                errorCode = "USER_TAKEOVER",
                errorMessage = "Action cancelled because user took over manual control",
                retryable = true,
            )
        }
        if (serviceDisplayId == null ||
            classifyDisplayLiveness(localDisplayId, serviceDisplayId) != DisplayLiveness.ACTIVE
        ) {
            return ActionFailureClassification(
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display was closed or the privileged service restarted; call phone_launch_app to reopen it",
                retryable = false,
                displayLost = true,
            )
        }
        if (currentEpoch != null && isExpectedEpochStale(expectedEpoch, currentEpoch)) {
            return ActionFailureClassification(
                errorCode = "STALE_EPOCH",
                errorMessage = "Action epoch $expectedEpoch is stale (current epoch is $currentEpoch); call phone_observe and retry",
                retryable = true,
            )
        }
        return ActionFailureClassification(
            errorCode = "ACTION_FAILED",
            errorMessage = "Action '$action' did not succeed on virtual display",
            retryable = false,
        )
    }

    fun isEnabledByUser(context: Context): Boolean =
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_ENABLED_BY_USER, false)

    fun setEnabledByUser(context: Context, enabled: Boolean) {
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_ENABLED_BY_USER, enabled)
            .apply()
        if (!enabled) {
            destroySession("disabled_by_user")
        }
        try {
            if (enabled) {
                com.longbridge.nsh.ConnectionService.ensureRunningIfDesired(context)
            }
            com.longbridge.nsh.ConnectionService.refreshPowerLocks()
        } catch (_: Throwable) {
        }
    }

    fun isAutoMuteEnabled(context: Context): Boolean =
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getBoolean(KEY_AUTO_MUTE, true)

    fun setAutoMuteEnabled(context: Context, enabled: Boolean) {
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_AUTO_MUTE, enabled)
            .apply()
    }

    fun hasOverlayPermission(context: Context): Boolean {
        if (VScreenAccessibilityService.isConnected()) return true
        return Settings.canDrawOverlays(context.applicationContext)
    }

    fun isBatteryUnrestricted(context: Context): Boolean {
        val pm = context.applicationContext.getSystemService(Context.POWER_SERVICE) as? PowerManager
            ?: return false
        return pm.isIgnoringBatteryOptimizations(context.packageName)
    }

    fun isScreenInteractive(context: Context): Boolean {
        val pm = context.applicationContext.getSystemService(Context.POWER_SERVICE) as? PowerManager
            ?: return true
        return try {
            pm.isInteractive
        } catch (_: Throwable) {
            true
        }
    }

    fun isDeviceLocked(context: Context): Boolean {
        val km = context.applicationContext.getSystemService(Context.KEYGUARD_SERVICE) as? KeyguardManager
            ?: return false
        return try {
            km.isDeviceLocked || km.isKeyguardLocked
        } catch (_: Throwable) {
            false
        }
    }

    fun isCapableAndReady(context: Context): Boolean =
        PrivilegeBridge.isApiSupported() &&
            isEnabledByUser(context) &&
            PrivilegeBridge.isReady()

    fun isDisplayActiveForUi(): Boolean =
        isDisplayActiveForUi(currentDisplayId.get(), stateRef.get(), selfTestActive.get())

    internal fun isDisplayActiveForUi(
        displayId: Int,
        state: ControlState,
        selfTestActive: Boolean,
    ): Boolean = displayId > 0 && (state != ControlState.IDLE || selfTestActive)

    fun buildStatusJson(context: Context): JSONObject {
        val app = context.applicationContext
        val mode = PrivilegeBridge.activeMode()
        val apiSupported = PrivilegeBridge.isApiSupported()
        val enabledByUser = isEnabledByUser(app)
        val privReady = PrivilegeBridge.isReady()
        val a11yReady = VScreenAccessibilityService.isConnected()
        val a11yMalfunctioning = !a11yReady && VScreenAccessibilityRecovery.isEnabledInSettings(app)
        val overlayReady = hasOverlayPermission(app)
        val batteryUnrestricted = isBatteryUnrestricted(app)
        val screenOn = isScreenInteractive(app)
        val deviceLocked = isDeviceLocked(app)
        val svc = PrivilegeBridge.currentService()
        if (currentDisplayId.get() > 0) {
            reconcileDisplayWithService(svc, "privileged_display_lost")
        }
        val displayId = currentDisplayId.get()
        val state = stateRef.get()
        val selfTest = selfTestActive.get()
        val displayActive = isDisplayActiveForUi(displayId, state, selfTest)
        val epoch = try {
            svc?.epoch ?: 0L
        } catch (_: Throwable) {
            0L
        }
        val missing = JSONArray()
        if (!apiSupported) missing.put("android_api_30")
        if (!enabledByUser) missing.put("user_toggle")
        if (!privReady) missing.put("privilege")
        if (!overlayReady) missing.put("overlay_permission")
        if (!a11yReady) missing.put("accessibility_service")

        return JSONObject().apply {
            put("android_api_level", Build.VERSION.SDK_INT)
            put("api_level", Build.VERSION.SDK_INT)
            put("api_supported", apiSupported)
            put("enabled_by_user", enabledByUser)
            put("auto_mute", isAutoMuteEnabled(app))
            put("privilege", mode)
            put("privilege_mode", mode)
            put("privilege_ready", privReady)
            put("shizuku_alive", PrivilegeBridge.isShizukuBinderAlive())
            put("shizuku_granted", PrivilegeBridge.isShizukuGranted())
            put("root_available", PrivilegeBridge.isRootAvailable())
            put("adb_paired", AdbKeyStore.isPaired(app))
            put("adb_pairing_active", WirelessAdbCoordinator.isPairingActive())
            WirelessAdbCoordinator.currentStatusMessage()?.let { put("adb_status_message", it) }
            put("usb_debugging_enabled", AdbKeyStore.isUsbDebuggingEnabled(app))
            put("local_adb_port_open", WirelessAdbCoordinator.isLocalTcpPortOpenCached())
            put("local_adb_authorized", AdbKeyStore.isLocalTcpAuthorized(app))
            put("local_adb_port", AdbKeyStore.getLocalTcpPort(app))
            put("write_secure_settings_granted", AdbKeyStore.hasWriteSecureSettings(app))
            put("a11y_enabled", a11yReady)
            put("accessibility_ready", a11yReady)
            put("a11y_malfunctioning", a11yMalfunctioning)
            put("accessibility_malfunctioning", a11yMalfunctioning)
            put("overlay_granted", overlayReady)
            put("overlay_ready", overlayReady)
            put("battery_unrestricted", batteryUnrestricted)
            put("screen_on", screenOn)
            put("device_locked", deviceLocked)
            put("ready", apiSupported && enabledByUser && privReady)
            put("missing_requirements", missing)
            put("control_state", state.wireValue)
            put("display_active", displayActive)
            if (displayId > 0) put("display_id", displayId)
            if (displayActive) {
                foregroundPackage.get()?.let { put("foreground_package", it) }
                foregroundLabel.get()?.let { put("foreground_app", it) }
            }
            put("self_test_active", selfTest)
            val policyCounts = VScreenAppPolicy.cachedCounts()
            put("blocked_app_count", policyCounts.first)
            put("read_only_app_count", policyCounts.second)
            put("width", currentWidth.get())
            put("height", currentHeight.get())
            put("rotation", currentRotation.get())
            put("dpi", currentDpi.get())
            put("epoch", epoch)
        }
    }

    suspend fun listInstalledApps(
        context: Context,
        filter: String?,
        includeSystem: Boolean = false,
        limit: Int = 120,
    ): JSONObject {
        val pm = context.applicationContext.packageManager
        val launcherIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val resolved = try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                pm.queryIntentActivities(
                    launcherIntent,
                    PackageManager.ResolveInfoFlags.of(0L),
                )
            } else {
                @Suppress("DEPRECATION")
                pm.queryIntentActivities(launcherIntent, 0)
            }
        } catch (t: Throwable) {
            Log.w(TAG, "queryIntentActivities failed", t)
            emptyList()
        }

        val query = filter?.trim()?.lowercase().orEmpty()
        val seen = HashSet<String>()
        val items = mutableListOf<Triple<String, String, Boolean>>()

        for (ri in resolved) {
            val ai = ri.activityInfo?.applicationInfo ?: continue
            val pkg = ai.packageName ?: continue
            if (pkg == context.packageName) continue // Never list Vibex itself
            if (!seen.add(pkg)) continue
            val isSystem = (ai.flags and ApplicationInfo.FLAG_SYSTEM) != 0
            if (isSystem && !includeSystem) continue
            val label = try {
                ri.loadLabel(pm)?.toString()?.trim().orEmpty().ifEmpty { pkg }
            } catch (_: Throwable) {
                pkg
            }
            if (query.isNotEmpty() &&
                !label.lowercase().contains(query) &&
                !pkg.lowercase().contains(query)
            ) {
                continue
            }
            items.add(Triple(label, pkg, isSystem))
        }

        items.sortWith(compareBy<Triple<String, String, Boolean>> { it.third }.thenBy { it.first.lowercase() })

        val arr = JSONArray()
        for ((label, pkg, isSystem) in items.take(limit.coerceIn(1, 300))) {
            arr.put(appEntryJson(context, pkg, label, 0, null, isSystem))
        }

        // Work profiles and cloned apps live under a non-zero Android user id.
        // Only a privileged shell can enumerate them, so this is best-effort.
        val profiles = try {
            PrivilegeBridge.currentService()?.listUserProfilesJson()
        } catch (_: Throwable) {
            null
        }
        var profileCount = 0
        if (!profiles.isNullOrBlank()) {
            try {
                val parsed: JSONArray = JSONObject(profiles).optJSONArray("profiles") ?: JSONArray()
                for (i in 0 until parsed.length()) {
                    val profile: JSONObject = parsed.optJSONObject(i) ?: continue
                    val userId = profile.optInt("user_id", 0)
                    if (userId <= 0) continue
                    val profileLabel = profile.optString("profile_label", "User $userId")
                    val packages = profile.optJSONArray("packages") ?: continue
                    for (j in 0 until packages.length()) {
                        val pkg = packages.optString(j, "").trim()
                        if (pkg.isEmpty() || !seen.add("$userId:$pkg")) continue
                        if (query.isNotEmpty() && !pkg.lowercase().contains(query)) continue
                        if (arr.length() >= limit.coerceIn(1, 300)) break
                        arr.put(appEntryJson(context, pkg, pkg, userId, profileLabel, false))
                        profileCount++
                    }
                }
            } catch (t: Throwable) {
                Log.w(TAG, "listUserProfilesJson parse failed", t)
            }
        }

        return JSONObject().apply {
            put("apps", arr)
            put("total", items.size + profileCount)
            put("profile_count", profileCount)
        }
    }

    private fun appEntryJson(
        context: Context,
        packageName: String,
        label: String,
        userId: Int,
        profileLabel: String?,
        isSystem: Boolean,
    ): JSONObject {
        val decision = VScreenAppPolicy.resolve(context, packageName)
        return JSONObject().apply {
            put("package_name", packageName)
            put("label", label)
            put("user_id", userId)
            profileLabel?.let { put("profile_label", it) }
            put("access_mode", decision.mode.wireValue)
            put("blocked", decision.mode == VScreenAppPolicy.AccessMode.BLOCKED)
            put("is_overridden", decision.isOverridden)
            decision.reason?.let { put("block_reason", it) }
            put("is_system", isSystem)
        }
    }

    /**
     * Ensures the virtual display and continuous frame-drain reader are active.
     */
    suspend fun ensureDisplayActive(context: Context): Pair<IVScreenPrivileged?, String?> {
        val app = context.applicationContext
        if (!PrivilegeBridge.isApiSupported()) {
            return Pair(null, "Android 11 (API 30) or higher is required for virtual screen")
        }
        if (!isEnabledByUser(app) && !selfTestActive.get()) {
            return Pair(null, "Phone virtual-screen control is turned off on this device")
        }
        val svc = PrivilegeBridge.ensureBound(app)
            ?: return Pair(
                null,
                "Privileged virtual-screen service is not active; pair via Wireless Debugging or authorize Shizuku",
            )

        val metrics = app.resources.displayMetrics
        val aspect = if (metrics.widthPixels > 0 && metrics.heightPixels > 0) {
            metrics.heightPixels.toFloat() / metrics.widthPixels.toFloat()
        } else {
            16f / 9f
        }
        val targetW = 720
        val targetH = (targetW * aspect).roundToInt().coerceIn(960, 1800)
        val targetDpi = 320

        synchronized(this) {
            if (imageReader == null || currentWidth.get() != targetW || currentHeight.get() != targetH) {
                stopImageDrainLocked()
                startImageDrainLocked(targetW, targetH)
            }
        }
        val surface = imageReader?.surface
            ?: return Pair(null, "Failed to allocate ImageReader surface")

        val displayId = try {
            svc.createOrAttachDisplay(surface, targetW, targetH, targetDpi)
        } catch (t: RemoteException) {
            Log.e(TAG, "createOrAttachDisplay failed with Binder error", t)
            onPrivilegedServiceLost("create_display_binder_died")
            return Pair(null, "createOrAttachDisplay failed: ${t.message}")
        } catch (t: Throwable) {
            Log.e(TAG, "createOrAttachDisplay failed", t)
            return Pair(null, "createOrAttachDisplay failed: ${t.message}")
        }
        if (displayId <= 0) {
            return Pair(null, "Failed to create virtual display (displayId=$displayId)")
        }
        currentDisplayId.set(displayId)
        currentWidth.set(targetW)
        currentHeight.set(targetH)
        currentDpi.set(targetDpi)
        return Pair(svc, null)
    }

    suspend fun launchApp(
        context: Context,
        packageName: String,
        userId: Int = 0,
        muteAudioOverride: Boolean? = null,
    ): RpcResult {
        val state = stateRef.get()
        if (state == ControlState.USER_STOPPED) {
            return RpcResult(
                ok = false,
                errorCode = "USER_STOPPED",
                errorMessage = "User stopped AI control on phone; start a new session or ask user to return control",
            )
        }
        if (state == ControlState.USER_TAKEOVER) {
            return RpcResult(
                ok = false,
                errorCode = "USER_TAKEOVER",
                errorMessage = "User currently holds manual control of the virtual screen",
                retryable = true,
            )
        }
        if (!VScreenPrivilegedService.isValidPackageName(packageName)) {
            return RpcResult(
                ok = false,
                errorCode = "INVALID_PACKAGE_NAME",
                errorMessage = "Invalid Android package name: $packageName",
            )
        }
        if (packageName == context.packageName) {
            return RpcResult(
                ok = false,
                errorCode = "SELF_PACKAGE_BLOCKED",
                errorMessage = "Refusing to launch Vibex inside its own virtual display",
            )
        }
        // Read-only apps may be opened for observation; `act` refuses to drive them.
        val launchDecision = VScreenAppPolicy.resolve(context, packageName)
        if (launchDecision.mode == VScreenAppPolicy.AccessMode.BLOCKED) {
            return RpcResult(
                ok = false,
                errorCode = "APP_BLOCKED",
                errorMessage = launchDecision.reason ?: "App is blocked by phone app policy",
            )
        }

        val (svc, err) = ensureDisplayActive(context)
        if (svc == null) {
            return RpcResult(ok = false, errorCode = "PRIVILEGE_UNAVAILABLE", errorMessage = err)
        }

        val mute = muteAudioOverride ?: isAutoMuteEnabled(context)
        val raw = try {
            svc.launchAppOnDisplayJson(packageName, userId, mute)
        } catch (t: Throwable) {
            return RpcResult(ok = false, errorCode = "LAUNCH_FAILED", errorMessage = t.message)
        }
        val json = try {
            JSONObject(raw)
        } catch (_: Throwable) {
            JSONObject().put("ok", false).put("message", raw)
        }
        if (!json.optBoolean("ok", false)) {
            val (code, message) = parseLaunchError(json)
            return RpcResult(
                ok = false,
                errorCode = code,
                errorMessage = message,
            )
        }

        val label = resolveAppLabel(context, packageName)
        foregroundPackage.set(packageName)
        foregroundActivity.set(json.optString("component", "").ifBlank { null })
        foregroundLabel.set(label)
        foregroundUserId.set(userId)
        manualTakeoverLocked.set(false)
        agentRequestedHandoff.set(false)
        lastMainTopPackage.set(mainTopPackage(svc))
        transitionState(ControlState.AI_ACTIVE)

        val epoch = try {
            svc.epoch
        } catch (_: Throwable) {
            0L
        }
        val out = JSONObject().apply {
            put("launched", true)
            put("package_name", packageName)
            put("foreground_package", packageName)
            foregroundActivity.get()?.let { put("foreground_activity", it) }
            put("app_label", label)
            put("display_id", currentDisplayId.get())
            put("epoch", epoch)
            put("width", currentWidth.get())
            put("height", currentHeight.get())
            put("control_state", stateRef.get().wireValue)
            put("screen_on", isScreenInteractive(context))
            put("device_locked", isDeviceLocked(context))
        }
        return RpcResult(ok = true, payloadJson = out)
    }

    private fun isHomeOrSystemSurface(context: Context, packageName: String): Boolean {
        if (packageName == context.packageName) return true
        if (packageName == "com.android.systemui" || packageName == "android") return true
        val homeIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
        val homeMatches = try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                context.packageManager.queryIntentActivities(
                    homeIntent,
                    PackageManager.ResolveInfoFlags.of(PackageManager.MATCH_DEFAULT_ONLY.toLong()),
                )
            } else {
                @Suppress("DEPRECATION")
                context.packageManager.queryIntentActivities(homeIntent, PackageManager.MATCH_DEFAULT_ONLY)
            }
        } catch (_: Throwable) {
            emptyList()
        }
        return homeMatches.any { it.activityInfo?.packageName == packageName }
    }

    /**
     * Moves the foreground user app on the phone's main screen (display 0)
     * into the virtual display while preserving its live activity stack.
     * Falls back to launching the same package on the virtual display when
     * Android refuses cross-display task reparenting.
     */
    suspend fun takeUserApp(
        context: Context,
        muteAudioOverride: Boolean? = null,
    ): RpcResult {
        val (svc, err) = ensureDisplayActive(context)
        if (svc == null) {
            return RpcResult(
                ok = false,
                errorCode = "PRIVILEGE_UNAVAILABLE",
                errorMessage = err ?: "Privileged virtual-screen service is unavailable",
            )
        }
        val topPkg = mainTopPackage(svc)?.trim().orEmpty()
        if (topPkg.isEmpty() || isHomeOrSystemSurface(context, topPkg)) {
            return RpcResult(
                ok = false,
                errorCode = "NO_USER_APP",
                errorMessage = "No user app is currently open on the main screen",
            )
        }
        val decision = VScreenAppPolicy.resolve(context, topPkg)
        if (decision.mode == VScreenAppPolicy.AccessMode.BLOCKED) {
            return RpcResult(
                ok = false,
                errorCode = "APP_BLOCKED",
                errorMessage = "App $topPkg is blocked by device policy",
            )
        }

        val mute = muteAudioOverride ?: isAutoMuteEnabled(context)
        val raw = try {
            svc.movePackageToVirtualDisplayJson(topPkg, 0, mute)
        } catch (t: Throwable) {
            return RpcResult(
                ok = false,
                errorCode = "HANDOFF_FAILED",
                errorMessage = "Failed to move main-screen app $topPkg: ${t.message}",
            )
        }
        val json = try {
            JSONObject(raw)
        } catch (_: Throwable) {
            JSONObject().put("ok", false)
        }
        val ok = json.optBoolean("ok", false)
        if (!ok) {
            return RpcResult(
                ok = false,
                errorCode = json.optString("code", "HANDOFF_FAILED"),
                errorMessage = json.optString("message", "Unable to move $topPkg to the virtual display"),
            )
        }

        val effectivePkg = json.optString("package_name", topPkg).ifBlank { topPkg }
        val label = resolveAppLabel(context, effectivePkg)
        foregroundPackage.set(effectivePkg)
        foregroundLabel.set(label)
        foregroundUserId.set(0)
        foregroundActivity.set(json.optString("foreground_activity", "").ifBlank { null })
        handedOffToMain.set(false)
        manualTakeoverLocked.set(false)
        agentRequestedHandoff.set(false)
        lastMainTopPackage.set(mainTopPackage(svc))
        VScreenHandoffNotifier.cancel(context)
        transitionState(ControlState.AI_ACTIVE)

        val epoch = syncDisplayMeta(context, svc).takeIf { it > 0L } ?: json.optLong("epoch", 0L)
        val out = JSONObject().apply {
            put("display_id", currentDisplayId.get())
            put("epoch", epoch)
            put("foreground_package", effectivePkg)
            foregroundActivity.get()?.let { put("foreground_activity", it) }
            put("app_label", label)
            put("width", currentWidth.get())
            put("height", currentHeight.get())
            put("moved_existing_task", json.optBoolean("moved_existing_task", false))
            put("fell_back_to_launch", json.optBoolean("fell_back_to_launch", false))
            put("control_state", stateRef.get().wireValue)
            put("screen_on", isScreenInteractive(context))
            put("device_locked", isDeviceLocked(context))
        }
        return RpcResult(ok = true, payloadJson = out)
    }

    /**
     * Moves the active app on the virtual display back to the user's main
     * screen, restores audio if requested, and optionally parks the display.
     */
    suspend fun presentToUser(
        context: Context,
        restoreAudio: Boolean = true,
        parkDisplay: Boolean = true,
    ): RpcResult {
        val displayId = currentDisplayId.get()
        if (displayId <= 0) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display is not active",
            )
        }
        val svc = PrivilegeBridge.currentService()
            ?: PrivilegeBridge.ensureBound(context)
            ?: run {
                onPrivilegedServiceLost("privileged_service_unavailable")
                return RpcResult(
                    ok = false,
                    errorCode = "PRIVILEGE_UNAVAILABLE",
                    errorMessage = "Privileged virtual-screen service is disconnected",
                )
            }
        if (!reconcileDisplayWithService(svc, "privileged_display_lost")) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display was closed or the privileged service restarted",
            )
        }

        val raw = try {
            svc.moveTopTaskToMainJson()
        } catch (t: Throwable) {
            return RpcResult(
                ok = false,
                errorCode = "HANDOFF_FAILED",
                errorMessage = "Unable to return app to main screen: ${t.message}",
            )
        }
        val json = try {
            JSONObject(raw)
        } catch (_: Throwable) {
            JSONObject().put("ok", false)
        }
        val moved = json.optBoolean("moved_to_main", json.optBoolean("ok", false))
        if (!moved) {
            return RpcResult(
                ok = false,
                errorCode = json.optString("code", "HANDOFF_FAILED"),
                errorMessage = json.optString("message", "Unable to return app to main screen"),
            )
        }

        if (restoreAudio) {
            try {
                svc.restoreAllMutedAudioJson()
            } catch (_: Throwable) {
            }
        }
        val pkg = json.optString("package_name", "").ifBlank { foregroundPackage.get() }
        val epoch = json.optLong("epoch", 0L).takeIf { it > 0L } ?: epochOf(svc)
        VScreenHandoffNotifier.cancel(context)
        if (parkDisplay) {
            parkSession()
        } else {
            handedOffToMain.set(true)
            manualTakeoverLocked.set(false)
            agentRequestedHandoff.set(true)
            transitionState(ControlState.USER_TAKEOVER)
        }
        return RpcResult(
            ok = true,
            payloadJson = JSONObject().apply {
                put("ok", true)
                put("moved_to_main", true)
                if (!pkg.isNullOrBlank()) put("package_name", pkg)
                put("epoch", epoch)
                put("parked", parkDisplay)
                put("control_state", stateRef.get().wireValue)
            },
        )
    }

    private fun syncDisplayMeta(context: Context, svc: IVScreenPrivileged): Long {
        var epoch = 0L
        try {
            val meta = JSONObject(svc.displayMetaJson)
            currentRotation.set(normalizeRotationDegrees(meta.optInt("rotation", 0)))
            val topPkg = meta.optString("foreground_package", "").trim()
            if (topPkg.isNotEmpty() && VScreenPrivilegedService.isValidPackageName(topPkg)) {
                val previous = foregroundPackage.getAndSet(topPkg)
                if (previous != topPkg || foregroundLabel.get().isNullOrBlank()) {
                    foregroundLabel.set(resolveAppLabel(context, topPkg))
                }
            }
            val topActivity = meta.optString("foreground_activity", "").trim()
            if (topActivity.isNotEmpty()) {
                foregroundActivity.set(topActivity)
            }
            epoch = svc.epoch
        } catch (_: Throwable) {
            // Keep last known metadata if binder query fails transiently.
        }
        return epoch
    }

    suspend fun observe(
        context: Context,
        includeScreenshot: Boolean = true,
        includeUiTree: Boolean = true,
        maxWidth: Int = 720,
        jpegQuality: Int = 75,
        waitStableMs: Long = 350L,
    ): RpcResult {
        val displayId = currentDisplayId.get()
        if (displayId <= 0) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display is not active; launch an app first",
            )
        }

        // Verify the privileged daemon still owns this virtual display before
        // serving cached frames; a restarted daemon starts with displayId = -1.
        val svc = PrivilegeBridge.currentService()
            ?: PrivilegeBridge.ensureBound(context)
        if (!reconcileDisplayWithService(svc, "privileged_display_lost") || svc == null) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display was closed or the privileged service restarted; call phone_launch_app to reopen it",
            )
        }

        // Brief stability wait so transitions settle before snapshot
        val budget = waitStableMs.coerceIn(0L, 1_500L)
        if (budget > 0L) {
            val deadline = System.currentTimeMillis() + budget
            while (System.currentTimeMillis() < deadline) {
                val last = lastFrameAtMs.get()
                if (last > 0L && System.currentTimeMillis() - last >= 120L) {
                    break
                }
                delay(40L)
            }
        }

        if (!reconcileDisplayWithService(svc, "privileged_display_lost")) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display was closed or the privileged service restarted; call phone_launch_app to reopen it",
            )
        }

        // Refresh rotation and real-time foreground app metadata.
        val epoch = syncDisplayMeta(context, svc)

        val jpegBytes = if (includeScreenshot) {
            encodeLatestFrameJpeg(maxWidth.coerceIn(240, 1080), jpegQuality.coerceIn(30, 95))
        } else {
            null
        }

        if (includeUiTree && VScreenAccessibilityRecovery.isMalfunctioning(context)) {
            VScreenAccessibilityRecovery.recoverIfNeeded(context, force = false)
        }

        var uiNodes = if (includeUiTree) {
            VScreenAccessibilityService.instance?.dumpUiTree(displayId, 80) ?: JSONArray()
        } else {
            JSONArray()
        }
        // A game, a canvas, or a WebView that publishes nothing leaves the tree
        // empty and the Agent blind. When the reader has enabled recognition and
        // the platform's own tree is too sparse to act on, the words are read
        // from the frame instead — and every box is labelled `source: ocr` so a
        // guess about pixels is never presented as a fact the platform stated.
        var ocrApplied = false
        if (includeUiTree && VScreenOcr.shouldRun(context, uiNodes.length())) {
            val frame = latestFrame.get()
            if (frame != null) {
                val startId = nextNodeIdAfter(uiNodes)
                val recognized = VScreenOcr.recognize(context, frame, displayId, startId = startId)
                if (recognized.length() > 0) {
                    ocrApplied = true
                    val merged = JSONArray()
                    for (i in 0 until uiNodes.length()) merged.put(uiNodes.get(i))
                    for (i in 0 until recognized.length()) merged.put(recognized.get(i))
                    uiNodes = merged
                }
            }
        }

        val seq = frameSeq.get()
        val now = System.currentTimeMillis()
        val payload = JSONObject().apply {
            put("snapshot_id", "snap-${now}-${seq}")
            put("display_id", displayId)
            put("epoch", epoch)
            put("width", currentWidth.get())
            put("height", currentHeight.get())
            put("rotation", currentRotation.get())
            put("control_state", stateRef.get().wireValue)
            foregroundPackage.get()?.let { put("foreground_package", it) }
            foregroundActivity.get()?.let { put("foreground_activity", it) }
            foregroundLabel.get()?.let { put("foreground_app", it) }
            put("accessibility_available", VScreenAccessibilityService.isConnected())
            put("ocr_applied", ocrApplied)
            put("nodes", uiNodes)
            put("ui_nodes", uiNodes)
            put("has_screenshot", jpegBytes != null)
            put("mime_type", "image/jpeg")
            put("frame_seq", seq)
            put("observed_at_ms", now)
            put("screen_on", isScreenInteractive(context))
            put("device_locked", isDeviceLocked(context))
        }
        return RpcResult(ok = true, payloadJson = payload, jpegBytes = jpegBytes)
    }

    suspend fun act(context: Context, request: JSONObject): RpcResult {
        val state = stateRef.get()
        if (state == ControlState.USER_STOPPED) {
            return RpcResult(
                ok = false,
                errorCode = "USER_STOPPED",
                errorMessage = "User stopped AI control on phone",
            )
        }
        if (state == ControlState.USER_TAKEOVER) {
            return RpcResult(
                ok = false,
                errorCode = "USER_TAKEOVER",
                errorMessage = "User currently holds manual control of the virtual screen",
                retryable = true,
            )
        }

        val displayId = currentDisplayId.get()
        if (displayId <= 0) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display is not active",
            )
        }

        val svc = PrivilegeBridge.currentService()
            ?: PrivilegeBridge.ensureBound(context)
            ?: run {
                onPrivilegedServiceLost("privileged_service_unavailable")
                return RpcResult(
                    ok = false,
                    errorCode = "PRIVILEGE_UNAVAILABLE",
                    errorMessage = "Privileged virtual-screen service is disconnected",
                )
            }

        if (!reconcileDisplayWithService(svc, "privileged_display_lost")) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display was closed or the privileged service restarted; call phone_launch_app to reopen it",
            )
        }

        val currentEpoch = try {
            svc.epoch
        } catch (t: Throwable) {
            onPrivilegedServiceLost("binder_ipc_error")
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Privileged virtual-screen service disconnected (${t.message}); call phone_launch_app to reopen it",
            )
        }
        val expectedEpoch = request.optLong("expected_epoch", 0L)
        if (isExpectedEpochStale(expectedEpoch, currentEpoch)) {
            return RpcResult(
                ok = false,
                errorCode = "STALE_EPOCH",
                errorMessage = "Action epoch $expectedEpoch is stale (current epoch is $currentEpoch); call phone_observe and retry",
                retryable = true,
            )
        }
        val epoch = if (expectedEpoch > 0L) expectedEpoch else currentEpoch

        val action = request.optString("action", "").lowercase()
        val params = request.optJSONObject("params") ?: request

        // Refresh real-time foreground package before enforcing per-app policy
        // so in-app redirects into a blocked/read-only app are caught immediately.
        syncDisplayMeta(context, svc)

        // Per-app user policy: read-only apps may be observed but never driven.
        val activePackage = foregroundPackage.get()
        if (activePackage != null && action != "wait") {
            if (activePackage == context.packageName) {
                return RpcResult(
                    ok = false,
                    errorCode = "SELF_PACKAGE_BLOCKED",
                    errorMessage = "Refusing to control Vibex inside its own virtual display",
                )
            }
            val decision = VScreenAppPolicy.resolve(context, activePackage)
            if (decision.mode == VScreenAppPolicy.AccessMode.BLOCKED) {
                return RpcResult(
                    ok = false,
                    errorCode = "APP_BLOCKED",
                    errorMessage = decision.reason ?: "App is blocked by phone app policy",
                )
            }
            if (decision.mode == VScreenAppPolicy.AccessMode.READ_ONLY) {
                return RpcResult(
                    ok = false,
                    errorCode = "APP_READ_ONLY",
                    errorMessage = "App is read-only by user app policy (AI may observe but not tap or type)",
                )
            }
        }

        // High-risk actions can require an on-device biometric confirmation the
        // Agent cannot satisfy remotely.
        var strongConfirmed = false
        val requireStrongConfirm = params.optBoolean(
            "require_strong_confirm",
            request.optBoolean("require_strong_confirm", false),
        )
        if (requireStrongConfirm) {
            val confirmReason = params.optString(
                "confirm_reason",
                request.optString("confirm_reason", "AI 请求执行敏感操作"),
            )
            val appLabel = foregroundLabel.get() ?: activePackage ?: "当前应用"
            val approved = StrongConfirmCoordinator.requestConfirmation(
                context = context,
                appName = appLabel,
                actionSummary = action,
                reason = confirmReason,
                timeoutMs = 45_000L,
            )
            if (!approved) {
                return RpcResult(
                    ok = false,
                    errorCode = "STRONG_CONFIRM_DENIED",
                    errorMessage = "User did not approve this sensitive action on the phone",
                )
            }
            strongConfirmed = true
        }

        transitionState(ControlState.AI_ACTIVE)
        var via = "privileged_input"
        val ok = try {
            when (action) {
                "tap", "long_press" -> {
                    val nodeId = extractNodeId(params)
                    val coords = resolveActionCoords(displayId, nodeId, params)
                        ?: return RpcResult(
                            ok = false,
                            errorCode = "INVALID_TARGET",
                            errorMessage = "tap requires valid node_id or (x, y) coordinates",
                        )
                    val duration = if (action == "long_press") {
                        params.optInt("duration_ms", 650).coerceIn(400, 3000)
                    } else {
                        params.optInt("duration_ms", 60).coerceIn(20, 400)
                    }
                    emitIndicator(AiIndicator("tap", coords.first, coords.second))
                    val injected = svc.injectTap(epoch, coords.first, coords.second, duration)
                    if (!injected && nodeId != null) {
                        via = "a11y_click"
                        VScreenAccessibilityService.instance?.clickNodeFallback(displayId, nodeId) == true
                    } else {
                        injected
                    }
                }

                "swipe" -> {
                    val coords = parseSwipeCoords(params)
                        ?: return RpcResult(
                            ok = false,
                            errorCode = "INVALID_PARAMS",
                            errorMessage = "swipe requires (x, y, x2, y2) or (x1, y1, x2, y2)",
                        )
                    val x1 = coords[0]
                    val y1 = coords[1]
                    val x2 = coords[2]
                    val y2 = coords[3]
                    val duration = params.optInt("duration_ms", 320).coerceIn(80, 2500)
                    emitIndicator(AiIndicator("swipe", x1, y1, x2, y2))
                    svc.injectSwipe(epoch, x1, y1, x2, y2, duration)
                }

                "scroll" -> {
                    val w = currentWidth.get().toFloat()
                    val h = currentHeight.get().toFloat()
                    val dir = params.optString("direction", "down").lowercase()
                    val (x1, y1, x2, y2) = when (dir) {
                        "up" -> listOf(w * 0.5f, h * 0.30f, w * 0.5f, h * 0.72f)
                        "left" -> listOf(w * 0.22f, h * 0.5f, w * 0.78f, h * 0.5f)
                        "right" -> listOf(w * 0.78f, h * 0.5f, w * 0.22f, h * 0.5f)
                        else -> listOf(w * 0.5f, h * 0.72f, w * 0.5f, h * 0.28f)
                    }
                    val duration = params.optInt("duration_ms", 350).coerceIn(80, 2500)
                    emitIndicator(AiIndicator("swipe", x1, y1, x2, y2))
                    svc.injectSwipe(epoch, x1, y1, x2, y2, duration)
                }

                "text", "type_text" -> {
                    val text = params.optString("text", "")
                    val nodeId = extractNodeId(params)
                    val clearFirst = params.optBoolean("clear_first", false)
                    val tierResult = injectTextThreeTier(svc, epoch, displayId, nodeId, text, clearFirst)
                    via = tierResult.second
                    tierResult.first
                }

                "key" -> {
                    val keyName = params.optString("key", "").lowercase()
                    val keyCode = mapKeyName(keyName)
                        ?: return RpcResult(
                            ok = false,
                            errorCode = "INVALID_KEY",
                            errorMessage = "Unsupported key: $keyName",
                        )
                    svc.injectKey(epoch, keyCode)
                }

                "wait" -> {
                    val ms = params.optLong("duration_ms", 500L).coerceIn(50L, 5000L)
                    delay(ms)
                    via = "wait"
                    true
                }

                else -> return RpcResult(
                    ok = false,
                    errorCode = "UNSUPPORTED_ACTION",
                    errorMessage = "Unsupported action: $action",
                )
            }
        } catch (t: RemoteException) {
            Log.w(TAG, "Action '$action' aborted by Binder RemoteException", t)
            onPrivilegedServiceLost("binder_died_during_act")
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Privileged virtual-screen service disconnected during '$action'; call phone_launch_app to reopen it",
            )
        }

        if (!ok) {
            val postSvcDisplayId = try {
                svc.displayId
            } catch (_: Throwable) {
                null
            }
            val postEpoch = try {
                svc.epoch
            } catch (_: Throwable) {
                null
            }
            val classification = classifyActionFailure(
                action = action,
                controlState = stateRef.get(),
                localDisplayId = displayId,
                serviceDisplayId = postSvcDisplayId,
                expectedEpoch = epoch,
                currentEpoch = postEpoch,
            )
            if (classification.displayLost) {
                onPrivilegedServiceLost("display_lost_during_act")
            }
            return RpcResult(
                ok = false,
                errorCode = classification.errorCode,
                errorMessage = classification.errorMessage,
                retryable = classification.retryable,
            )
        }

        val finalEpoch = try {
            svc.epoch
        } catch (_: Throwable) {
            epoch
        }
        // Main-screen spillover detection: the action must never have moved the
        // controlled app onto the user's primary display. Only a transition
        // counts, so an app the user already had open on the main screen does
        // not look like a spillover.
        val openedElsewherePackage =
            if (action == "tap" || action == "long_press" || action == "key") {
                detectMainScreenSpillover(svc, context)
            } else {
                null
            }

        val payload = JSONObject().apply {
            put("action", action)
            put("ok", true)
            put("via", via)
            put("epoch", finalEpoch)
            put("display_id", displayId)
            put("control_state", stateRef.get().wireValue)
            foregroundPackage.get()?.let { put("foreground_package", it) }
            put("opened_elsewhere", openedElsewherePackage != null)
            if (openedElsewherePackage != null) {
                put("opened_elsewhere_package", openedElsewherePackage)
            }
            put("strong_confirmed", strongConfirmed)
        }

        if (openedElsewherePackage != null) {
            handedOffToMain.set(true)
            transitionState(ControlState.USER_TAKEOVER)
            VScreenHandoffNotifier.show(
                context = context,
                appLabel = foregroundLabel.get() ?: openedElsewherePackage,
                reason = "应用已跳到主屏，AI 已暂停，请处理后再交还",
                movedToMain = true,
            )
        }
        return RpcResult(ok = true, payloadJson = payload)
    }

    private fun epochOf(svc: IVScreenPrivileged): Long = try {
        svc.epoch
    } catch (_: Throwable) {
        0L
    }

    private fun mainTopPackage(svc: IVScreenPrivileged): String? {
        val raw = try {
            svc.getMainTopAppJson()
        } catch (_: Throwable) {
            return null
        }
        return try {
            JSONObject(raw).optString("foreground_package", "").ifEmpty { null }
        } catch (_: Throwable) {
            null
        }
    }

    private fun detectMainScreenSpillover(
        svc: IVScreenPrivileged,
        context: Context,
    ): String? {
        val controlled = foregroundPackage.get() ?: return null
        if (controlled == context.packageName) return null
        val after = mainTopPackage(svc) ?: return null
        // The previous value is unknown only on the first action of a session,
        // where a spillover cannot be attributed to this action anyway.
        val before = lastMainTopPackage.getAndSet(after)
        return after.takeIf { it == controlled && it != before }
    }

    /**
     * Hands the virtual-screen task to the user's main screen (`to_user`) or
     * brings it back to the virtual display (`from_user`).
     */
    suspend fun handoff(
        context: Context,
        direction: String,
        reason: String,
        moveToMain: Boolean,
        localUserApproved: Boolean = false,
    ): RpcResult {
        val state = stateRef.get()
        if (state == ControlState.USER_STOPPED) {
            return RpcResult(
                ok = false,
                errorCode = "USER_STOPPED",
                errorMessage = "User stopped AI control on phone; a handoff cannot resume it",
            )
        }
        val displayId = currentDisplayId.get()
        if (displayId <= 0) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display is not active",
            )
        }
        val svc = PrivilegeBridge.currentService()
            ?: PrivilegeBridge.ensureBound(context)
            ?: run {
                onPrivilegedServiceLost("privileged_service_unavailable")
                return RpcResult(
                    ok = false,
                    errorCode = "PRIVILEGE_UNAVAILABLE",
                    errorMessage = "Privileged virtual-screen service is disconnected",
                )
            }
        if (!reconcileDisplayWithService(svc, "privileged_display_lost")) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display was closed or the privileged service restarted; call phone_launch_app to reopen it",
            )
        }

        val appLabel = foregroundLabel.get() ?: foregroundPackage.get() ?: "当前应用"
        if (direction == "from_user") {
            if (!localUserApproved &&
                !canRemoteResumeFromUser(
                    state = state,
                    manualTakeoverLocked = manualTakeoverLocked.get(),
                    agentRequestedHandoff = agentRequestedHandoff.get(),
                )
            ) {
                return RpcResult(
                    ok = false,
                    errorCode = "USER_TAKEOVER",
                    errorMessage = "User took over manual control on the phone; only the user on the phone can return control to AI",
                )
            }
            val pkg = foregroundPackage.get()
                ?: return RpcResult(
                    ok = false,
                    errorCode = "HANDOFF_FAILED",
                    errorMessage = "No foreground app to bring back to the virtual display",
                )
            // If the app never left the virtual display (a plain takeover), there
            // is nothing to move back and relaunching would reset its UI state.
            if (!handedOffToMain.get()) {
                VScreenHandoffNotifier.cancel(context)
                manualTakeoverLocked.set(false)
                agentRequestedHandoff.set(false)
                transitionState(ControlState.AI_ACTIVE)
                return RpcResult(
                    ok = true,
                    payloadJson = JSONObject().apply {
                        put("ok", true)
                        put("direction", "from_user")
                        put("control_state", stateRef.get().wireValue)
                        put("epoch", epochOf(svc))
                        put("moved_to_main", false)
                        put("returned_to_virtual", true)
                        put("foreground_package", pkg)
                    },
                )
            }
            val userId = foregroundUserId.get()
            val mute = isAutoMuteEnabled(context)
            val raw = try {
                svc.movePackageToVirtualDisplayJson(pkg, userId, mute)
            } catch (t: Throwable) {
                return RpcResult(ok = false, errorCode = "HANDOFF_FAILED", errorMessage = t.message)
            }
            val json = try {
                JSONObject(raw)
            } catch (_: Throwable) {
                JSONObject().put("ok", false)
            }
            val returned = json.optBoolean("returned_to_virtual", json.optBoolean("ok", false))
            if (!returned) {
                return RpcResult(
                    ok = false,
                    errorCode = json.optString("code", "HANDOFF_FAILED"),
                    errorMessage = json.optString("message", "Unable to return $pkg to the virtual display"),
                )
            }
            VScreenHandoffNotifier.cancel(context)
            handedOffToMain.set(false)
            manualTakeoverLocked.set(false)
            agentRequestedHandoff.set(false)
            transitionState(ControlState.AI_ACTIVE)
            val epoch = try {
                svc.epoch
            } catch (_: Throwable) {
                json.optLong("epoch", 0L)
            }
            return RpcResult(
                ok = true,
                payloadJson = JSONObject().apply {
                    put("ok", true)
                    put("direction", "from_user")
                    put("control_state", stateRef.get().wireValue)
                    put("epoch", epoch)
                    put("moved_to_main", false)
                    put("returned_to_virtual", true)
                    put("foreground_package", json.optString("package_name", pkg))
                },
            )
        }

        // to_user: fence the Agent first, then optionally move the task to display 0.
        var moved = false
        var epoch = 0L
        if (moveToMain) {
            val raw = try {
                svc.moveTopTaskToMainJson()
            } catch (t: Throwable) {
                Log.w(TAG, "moveTopTaskToMainJson failed", t)
                null
            }
            if (!raw.isNullOrBlank()) {
                val json = try {
                    JSONObject(raw)
                } catch (_: Throwable) {
                    JSONObject()
                }
                moved = json.optBoolean("moved_to_main", false)
                epoch = json.optLong("epoch", 0L)
            }
        } else {
            try {
                epoch = svc.fenceAndCancel("handoff_to_user")
            } catch (_: Throwable) {
            }
        }
        if (epoch <= 0L) {
            epoch = try {
                svc.epoch
            } catch (_: Throwable) {
                0L
            }
        }
        handedOffToMain.set(moved)
        agentRequestedHandoff.set(true)
        transitionState(ControlState.USER_TAKEOVER)
        VScreenHandoffNotifier.show(context, appLabel, reason, moved)
        return RpcResult(
            ok = true,
            payloadJson = JSONObject().apply {
                put("ok", true)
                put("direction", "to_user")
                put("control_state", stateRef.get().wireValue)
                put("epoch", epoch)
                put("moved_to_main", moved)
                put("returned_to_virtual", false)
                foregroundPackage.get()?.let { put("foreground_package", it) }
            },
        )
    }

    /**
     * Immediate user takeover from overlay or fullscreen viewer.
     */
    fun userTakeover() {
        manualTakeoverLocked.set(true)
        agentRequestedHandoff.set(false)
        try {
            PrivilegeBridge.currentService()?.fenceAndCancel("user_takeover")
        } catch (t: Throwable) {
            Log.w(TAG, "fenceAndCancel(user_takeover) failed", t)
        }
        transitionState(ControlState.USER_TAKEOVER)
    }

    /**
     * Brings the handed-off app back onto the virtual display and resumes AI
     * control. Falls back to a plain state transition when the move is not
     * possible (for example the user already closed the app).
     */
    fun requestReturnToAi(context: Context) {
        val app = context.applicationContext
        if (currentDisplayId.get() <= 0) {
            returnToAi()
            return
        }
        // A takeover that never moved the app keeps it on the virtual display,
        // so only the handoff case needs the app moved back.
        if (!handedOffToMain.get()) {
            VScreenHandoffNotifier.cancel(app)
            returnToAi()
            return
        }
        scope.launch {
            val result = try {
                handoff(
                    context = app,
                    direction = "from_user",
                    reason = "user_returned_control",
                    moveToMain = false,
                    localUserApproved = true,
                )
            } catch (t: Throwable) {
                Log.w(TAG, "handoff(from_user) failed", t)
                null
            }
            if (result == null || !result.ok) {
                // The user may have closed the app; release the fence anyway.
                handedOffToMain.set(false)
                returnToAi()
            }
        }
    }

    /**
     * Hands virtual-screen control back to the PC Agent.
     */
    fun returnToAi() {
        manualTakeoverLocked.set(false)
        agentRequestedHandoff.set(false)
        if (currentDisplayId.get() > 0) {
            transitionState(ControlState.AI_ACTIVE)
        } else {
            transitionState(ControlState.IDLE)
        }
    }

    /**
     * Hard-stops AI control immediately (overlay red button, notification action,
     * or Mobile UI emergency stop).
     */
    fun userStop(reason: String = "user_emergency_stop") {
        try {
            PrivilegeBridge.currentService()?.fenceAndCancel(reason)
        } catch (t: Throwable) {
            Log.w(TAG, "fenceAndCancel($reason) failed", t)
        }
        transitionState(ControlState.USER_STOPPED)
    }

    /**
     * Forwards a direct user touch from the overlay or fullscreen viewer during
     * `USER_TAKEOVER` (or local self-test) directly onto the virtual display.
     */
    fun forwardUserTouch(
        action: Int,
        normX: Float,
        normY: Float,
        downTime: Long,
        eventTime: Long,
    ): Boolean {
        val state = stateRef.get()
        if (state != ControlState.USER_TAKEOVER && !selfTestActive.get()) return false
        val svc = PrivilegeBridge.currentService() ?: return false
        val x = (normX.coerceIn(0f, 1f)) * currentWidth.get().toFloat()
        val y = (normY.coerceIn(0f, 1f)) * currentHeight.get().toFloat()
        return try {
            svc.injectTouchEvent(svc.epoch, action, x, y, downTime, eventTime)
        } catch (t: Throwable) {
            Log.w(TAG, "forwardUserTouch failed", t)
            false
        }
    }

    fun parkSession() {
        selfTestActive.set(false)
        streamStop()
        synchronized(this) {
            stopImageDrainLocked()
        }
        try {
            PrivilegeBridge.currentService()?.parkDisplay()
        } catch (t: Throwable) {
            Log.w(TAG, "parkDisplay failed", t)
        }
        foregroundPackage.set(null)
        foregroundActivity.set(null)
        foregroundLabel.set(null)
        handedOffToMain.set(false)
        manualTakeoverLocked.set(false)
        agentRequestedHandoff.set(false)
        lastMainTopPackage.set(null)
        latestFrame.set(null)
        lastFrameAtMs.set(0L)
        transitionState(ControlState.IDLE, forceNotify = true)
    }

    fun destroySession(reason: String = "session_end") {
        selfTestActive.set(false)
        streamStop()
        synchronized(this) {
            stopImageDrainLocked()
        }
        try {
            PrivilegeBridge.currentService()?.let { svc ->
                svc.fenceAndCancel(reason)
                svc.destroyDisplay()
            }
        } catch (t: Throwable) {
            Log.w(TAG, "destroyDisplay failed", t)
        }
        currentDisplayId.set(-1)
        foregroundPackage.set(null)
        foregroundActivity.set(null)
        foregroundLabel.set(null)
        handedOffToMain.set(false)
        manualTakeoverLocked.set(false)
        agentRequestedHandoff.set(false)
        lastMainTopPackage.set(null)
        latestFrame.set(null)
        lastFrameAtMs.set(0L)
        transitionState(ControlState.IDLE, forceNotify = true)
        for (l in listeners) {
            try {
                l.onDisplayClosed(reason)
            } catch (_: Throwable) {
            }
        }
    }

    /**
     * Resets local virtual-display state when the privileged daemon dies or
     * restarts without the previously created VirtualDisplay.
     *
     * Unlike [destroySession], this never calls Binder teardown on a dead or
     * mismatched service and only notifies [Listener.onDisplayClosed] when an
     * active display or non-idle session state was held.
     */
    internal fun onPrivilegedServiceLost(reason: String) {
        val prevDisplayId = currentDisplayId.getAndSet(-1)
        val prevState = stateRef.get()
        val hadActiveState = prevDisplayId > 0 || prevState != ControlState.IDLE || latestFrame.get() != null
        selfTestActive.set(false)
        streamStop()
        synchronized(this) {
            stopImageDrainLocked()
        }
        foregroundPackage.set(null)
        foregroundActivity.set(null)
        foregroundLabel.set(null)
        handedOffToMain.set(false)
        manualTakeoverLocked.set(false)
        agentRequestedHandoff.set(false)
        lastMainTopPackage.set(null)
        latestFrame.set(null)
        lastFrameAtMs.set(0L)
        transitionState(ControlState.IDLE, forceNotify = hadActiveState)
        if (hadActiveState) {
            Log.w(TAG, "Resetting stale virtual-display state (prevDisplayId=$prevDisplayId, reason=$reason)")
            for (l in listeners) {
                try {
                    l.onDisplayClosed(reason)
                } catch (_: Throwable) {
                }
            }
        }
    }

    private fun reconcileDisplayWithService(svc: IVScreenPrivileged?, reason: String): Boolean {
        val localDisplayId = currentDisplayId.get()
        if (localDisplayId <= 0) return false
        if (svc == null) {
            onPrivilegedServiceLost(reason)
            return false
        }
        val serviceDisplayId = try {
            svc.displayId
        } catch (_: Throwable) {
            -1
        }
        if (classifyDisplayLiveness(localDisplayId, serviceDisplayId) != DisplayLiveness.ACTIVE) {
            onPrivilegedServiceLost(reason)
            return false
        }
        return true
    }

    suspend fun startLocalSelfTest(context: Context): RpcResult {
        selfTestActive.set(true)
        val result = launchApp(context, "com.android.settings", 0, muteAudioOverride = false)
        if (!result.ok) {
            selfTestActive.set(false)
        } else {
            transitionState(ControlState.USER_TAKEOVER)
        }
        return result
    }

    fun stopLocalSelfTest() {
        if (selfTestActive.getAndSet(false)) {
            destroySession("self_test_finished")
        }
    }

    // -------------------------------------------------------------------------
    // Internals
    // -------------------------------------------------------------------------

    private fun transitionState(newState: ControlState, forceNotify: Boolean = false) {
        val prev = stateRef.getAndSet(newState)
        if (prev != newState || forceNotify) {
            val fg = foregroundLabel.get() ?: foregroundPackage.get()
            val did = currentDisplayId.get()
            for (l in listeners) {
                try {
                    l.onStateChanged(newState, fg, did)
                } catch (_: Throwable) {
                }
            }
        }
    }

    private fun emitIndicator(indicator: AiIndicator) {
        for (l in listeners) {
            try {
                l.onAiIndicator(indicator)
            } catch (_: Throwable) {
            }
        }
    }

    private fun startImageDrainLocked(width: Int, height: Int) {
        val thread = HandlerThread("VibexVScreenFrameDrain").apply { start() }
        val handler = Handler(thread.looper)
        val reader = ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 3)
        reader.setOnImageAvailableListener({ r ->
            val image = try {
                r.acquireLatestImage()
            } catch (_: Throwable) {
                null
            } ?: return@setOnImageAvailableListener
            try {
                val plane = image.planes[0]
                val buffer = plane.buffer
                val pixelStride = plane.pixelStride
                val rowStride = plane.rowStride
                val rowPadding = rowStride - pixelStride * width
                val paddedW = width + rowPadding / pixelStride

                var rawBmp = reusableBufferBitmap
                if (rawBmp == null || rawBmp.width != paddedW || rawBmp.height != height) {
                    rawBmp?.recycle()
                    rawBmp = Bitmap.createBitmap(paddedW, height, Bitmap.Config.ARGB_8888)
                    reusableBufferBitmap = rawBmp
                }
                rawBmp.copyPixelsFromBuffer(buffer)
                val cropped = if (paddedW != width) {
                    Bitmap.createBitmap(rawBmp, 0, 0, width, height)
                } else {
                    rawBmp.copy(Bitmap.Config.ARGB_8888, false)
                }
                val upright = rotateBitmapIfNeeded(cropped, currentRotation.get())
                if (upright !== cropped) cropped.recycle()

                latestFrame.set(upright)
                frameSeq.incrementAndGet()
                lastFrameAtMs.set(System.currentTimeMillis())

                for (l in listeners) {
                    try {
                        l.onFrameUpdated(upright)
                    } catch (_: Throwable) {
                    }
                }
                // A watched panel is served from the same drain: the frame is
                // already in hand, so streaming costs an encode rather than a
                // second capture.
                try {
                    pumpLiveFrame()
                } catch (t: Throwable) {
                    Log.w(TAG, "Live frame pump failed", t)
                }
            } catch (t: Throwable) {
                Log.w(TAG, "Frame drain error", t)
            } finally {
                try {
                    image.close()
                } catch (_: Throwable) {
                }
            }
        }, handler)

        drainThread = thread
        drainHandler = handler
        imageReader = reader
    }

    private fun stopImageDrainLocked() {
        try {
            imageReader?.setOnImageAvailableListener(null, null)
            imageReader?.close()
        } catch (_: Throwable) {
        }
        imageReader = null
        try {
            drainThread?.quitSafely()
        } catch (_: Throwable) {
        }
        drainThread = null
        drainHandler = null
        reusableBufferBitmap?.recycle()
        reusableBufferBitmap = null
    }

    private fun rotateBitmapIfNeeded(src: Bitmap, surfaceRotation: Int): Bitmap {
        val degrees = when (normalizeRotationDegrees(surfaceRotation)) {
            90 -> 90f
            180 -> 180f
            270 -> 270f
            else -> return src
        }
        val m = Matrix().apply { postRotate(degrees) }
        return Bitmap.createBitmap(src, 0, 0, src.width, src.height, m, true)
    }

    /**
     * One open live stream, as the phone is currently pushing it.
     *
     * The phone owns the cadence: it encodes on its own drain thread and drops
     * frames it cannot keep up with. Nothing queues unboundedly here — a stream
     * that falls behind shows an older picture rather than growing a backlog.
     */
    private class LiveStream(
        val streamId: String,
        val fps: Int,
        val maxWidth: Int,
        val jpegQuality: Int,
        val skipUnchanged: Boolean,
    ) {
        val frameIntervalMs: Long = (1_000L / fps.coerceIn(1, 15))
        @Volatile
        var stopped: Boolean = false
        var lastSentAtMs: Long = 0L
        /** Hash of the pixels last sent, so an unchanged screen costs nothing. */
        var lastFrameHash: Int = 0
        var sequence: Long = 0L
        var sentFrames: Long = 0L
        var skippedFrames: Long = 0L
    }

    private val liveStream = AtomicReference<LiveStream?>(null)

    private fun frameHash(bitmap: Bitmap): Int {
        // Sampling a grid rather than every pixel: this runs on the drain
        // thread and only needs to answer "is this the same screen", not to
        // survive a cryptographic comparison.
        val stepX = (bitmap.width / 16).coerceAtLeast(1)
        val stepY = (bitmap.height / 32).coerceAtLeast(1)
        var hash = 17
        var y = 0
        while (y < bitmap.height) {
            var x = 0
            while (x < bitmap.width) {
                hash = hash * 31 + bitmap.getPixel(x, y)
                x += stepX
            }
            y += stepY
        }
        return hash
    }

    /**
     * Starts pushing live frames to the paired PC.
     *
     * Restarting replaces the running stream instead of adding a second one:
     * the reader changing quality must not leave the previous stream encoding
     * in the background.
     */
    fun streamStart(
        context: Context,
        fps: Int,
        maxWidth: Int,
        jpegQuality: Int,
        skipUnchanged: Boolean,
    ): RpcResult {
        val displayId = currentDisplayId.get()
        if (displayId <= 0 || !reconcileDisplayWithService(PrivilegeBridge.currentService(), "privileged_display_lost")) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "Virtual display is not active; launch an app first",
            )
        }
        if (latestFrame.get() == null) {
            return RpcResult(
                ok = false,
                errorCode = "DISPLAY_NOT_ACTIVE",
                errorMessage = "No frame has been captured yet",
            )
        }
        val effectiveFps = fps.coerceIn(1, 15)
        val effectiveWidth = maxWidth.coerceIn(240, 1080)
        val effectiveQuality = jpegQuality.coerceIn(30, 95)
        val stream = LiveStream(
            streamId = "phone-stream-${System.currentTimeMillis()}",
            fps = effectiveFps,
            maxWidth = effectiveWidth,
            jpegQuality = effectiveQuality,
            skipUnchanged = skipUnchanged,
        )
        liveStream.set(stream)
        PhoneStreamPump.start()
        // Static screens do not trigger `OnImageAvailableListener`, so push
        // the current `latestFrame` immediately onto the drain thread.
        val handler = drainHandler
        if (handler != null) {
            handler.post {
                try {
                    pumpLiveFrame(forceFirst = true)
                } catch (t: Throwable) {
                    Log.w(TAG, "Initial live frame push failed", t)
                }
            }
        } else {
            scope.launch {
                try {
                    pumpLiveFrame(forceFirst = true)
                } catch (t: Throwable) {
                    Log.w(TAG, "Initial live frame push failed", t)
                }
            }
        }
        return RpcResult(
            ok = true,
            payloadJson = JSONObject().apply {
                put("ok", true)
                put("stream_id", stream.streamId)
                put("fps", effectiveFps)
                put("max_width", effectiveWidth)
                put("jpeg_quality", effectiveQuality)
                put("skip_unchanged", skipUnchanged)
                put("stopped", false)
            },
        )
    }

    /** Stops pushing live frames. Safe to call when no stream is running. */
    fun streamStop(): RpcResult {
        val previous = liveStream.getAndSet(null)
        previous?.stopped = true
        PhoneStreamPump.stop()
        return RpcResult(
            ok = true,
            payloadJson = JSONObject().apply {
                put("ok", true)
                if (previous != null) put("stream_id", previous.streamId)
                put("fps", previous?.fps ?: 0)
                put("max_width", previous?.maxWidth ?: 0)
                put("jpeg_quality", previous?.jpegQuality ?: 0)
                put("skip_unchanged", previous?.skipUnchanged ?: true)
                put("stopped", true)
            },
        )
    }

    /**
     * Encodes and hands over one frame if the stream is due for it.
     *
     * Called from the frame drain thread, so it must stay cheap: the cadence
     * check and the unchanged-pixel check both run before any encoding.
     */
    internal fun pumpLiveFrame(forceFirst: Boolean = false) {
        val stream = liveStream.get() ?: return
        synchronized(stream) {
            if (stream.stopped) return
            val isFirstPush = forceFirst && stream.sentFrames == 0L
            val now = System.currentTimeMillis()
            if (!isFirstPush && now - stream.lastSentAtMs < stream.frameIntervalMs) return
            val frame = latestFrame.get() ?: return
            if (stream.skipUnchanged) {
                val hash = frameHash(frame)
                if (!isFirstPush && stream.sentFrames > 0L && hash == stream.lastFrameHash) {
                    stream.skippedFrames++
                    return
                }
                stream.lastFrameHash = hash
            }
            val jpeg = encodeLatestFrameJpeg(stream.maxWidth, stream.jpegQuality) ?: return
            stream.lastSentAtMs = now
            stream.sequence++
            stream.sentFrames++
            PhoneStreamPump.publish(stream.streamId, stream.sequence, jpeg)
        }
    }

    private fun encodeLatestFrameJpeg(maxWidth: Int, quality: Int): ByteArray? {
        val src = latestFrame.get() ?: return null
        val target = if (src.width > maxWidth) {
            val scale = maxWidth.toFloat() / src.width.toFloat()
            val newH = (src.height * scale).roundToInt().coerceAtLeast(1)
            Bitmap.createScaledBitmap(src, maxWidth, newH, true)
        } else {
            src
        }
        return try {
            val out = ByteArrayOutputStream()
            target.compress(Bitmap.CompressFormat.JPEG, quality, out)
            out.toByteArray()
        } catch (t: Throwable) {
            Log.w(TAG, "JPEG encode failed", t)
            null
        } finally {
            if (target !== src) target.recycle()
        }
    }

    private fun extractNodeId(params: JSONObject): String? {
        if (!params.has("node_id") || params.isNull("node_id")) return null
        val raw = params.opt("node_id") ?: return null
        return raw.toString().trim().ifEmpty { null }
    }

    private fun resolveActionCoords(
        displayId: Int,
        nodeId: String?,
        params: JSONObject,
    ): Pair<Float, Float>? {
        if (!nodeId.isNullOrBlank()) {
            VScreenAccessibilityService.instance?.resolveNodeCenter(displayId, nodeId)?.let {
                return it
            }
        }
        val x = params.optDouble("x", Double.NaN).toFloat()
        val y = params.optDouble("y", Double.NaN).toFloat()
        if (!x.isNaN() && !y.isNaN()) {
            return Pair(x, y)
        }
        return null
    }

    private fun injectTextThreeTier(
        svc: IVScreenPrivileged,
        epoch: Long,
        displayId: Int,
        nodeId: String?,
        text: String,
        clearFirst: Boolean,
    ): Pair<Boolean, String> {
        // Tier 1: AccessibilityService ACTION_SET_TEXT (no clipboard side effects)
        val a11y = VScreenAccessibilityService.instance
        if (a11y != null && a11y.setTextOnNode(displayId, nodeId, text)) {
            return Pair(true, "a11y_set_text")
        }
        if (clearFirst) {
            svc.injectKey(epoch, KeyEvent.KEYCODE_DEL)
        }
        // Tier 3: Clipboard paste on virtual display with IS_SENSITIVE + restore
        return Pair(svc.injectTextViaClipboard(epoch, text), "clipboard_paste")
    }

    private fun mapKeyName(name: String): Int? = when (name) {
        "back" -> KeyEvent.KEYCODE_BACK
        "home" -> KeyEvent.KEYCODE_HOME
        "enter", "return" -> KeyEvent.KEYCODE_ENTER
        "delete", "backspace" -> KeyEvent.KEYCODE_DEL
        "recents", "app_switch" -> KeyEvent.KEYCODE_APP_SWITCH
        "escape", "esc" -> KeyEvent.KEYCODE_ESCAPE
        "tab" -> KeyEvent.KEYCODE_TAB
        "space" -> KeyEvent.KEYCODE_SPACE
        "up" -> KeyEvent.KEYCODE_DPAD_UP
        "down" -> KeyEvent.KEYCODE_DPAD_DOWN
        "left" -> KeyEvent.KEYCODE_DPAD_LEFT
        "right" -> KeyEvent.KEYCODE_DPAD_RIGHT
        else -> null
    }

    private fun resolveAppLabel(context: Context, packageName: String): String {
        return try {
            val pm = context.applicationContext.packageManager
            val ai = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                pm.getApplicationInfo(packageName, PackageManager.ApplicationInfoFlags.of(0L))
            } else {
                @Suppress("DEPRECATION")
                pm.getApplicationInfo(packageName, 0)
            }
            pm.getApplicationLabel(ai)?.toString()?.trim().orEmpty().ifEmpty { packageName }
        } catch (_: Throwable) {
            packageName
        }
    }
}
