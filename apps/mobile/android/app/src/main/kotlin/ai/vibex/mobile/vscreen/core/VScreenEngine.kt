package ai.vibex.mobile.vscreen.core

import ai.vibex.mobile.vscreen.IVScreenPrivileged
import ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityService
import ai.vibex.mobile.vscreen.adb.AdbKeyStore
import ai.vibex.mobile.vscreen.adb.WirelessAdbCoordinator
import ai.vibex.mobile.vscreen.priv.PrivilegeBridge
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
import android.provider.Settings
import android.util.Log
import android.view.KeyEvent
import kotlinx.coroutines.delay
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
    private val foregroundLabel = AtomicReference<String?>(null)
    private val selfTestActive = AtomicBoolean(false)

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
    fun getForegroundLabel(): String? = foregroundLabel.get()
    fun getDisplaySize(): Pair<Int, Int> = Pair(currentWidth.get(), currentHeight.get())
    fun isSelfTestActive(): Boolean = selfTestActive.get()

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

    fun isCapableAndReady(context: Context): Boolean =
        PrivilegeBridge.isApiSupported() &&
            isEnabledByUser(context) &&
            PrivilegeBridge.isReady()

    fun buildStatusJson(context: Context): JSONObject {
        val app = context.applicationContext
        val mode = PrivilegeBridge.activeMode()
        val apiSupported = PrivilegeBridge.isApiSupported()
        val enabledByUser = isEnabledByUser(app)
        val privReady = PrivilegeBridge.isReady()
        val a11yReady = VScreenAccessibilityService.isConnected()
        val overlayReady = hasOverlayPermission(app)
        val batteryUnrestricted = isBatteryUnrestricted(app)
        val displayId = currentDisplayId.get()
        val state = stateRef.get()
        val epoch = try {
            PrivilegeBridge.currentService()?.epoch ?: 0L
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
            put("a11y_enabled", a11yReady)
            put("accessibility_ready", a11yReady)
            put("overlay_granted", overlayReady)
            put("overlay_ready", overlayReady)
            put("battery_unrestricted", batteryUnrestricted)
            put("ready", apiSupported && enabledByUser && privReady)
            put("missing_requirements", missing)
            put("control_state", state.wireValue)
            put("display_active", displayId > 0)
            if (displayId > 0) put("display_id", displayId)
            foregroundPackage.get()?.let { put("foreground_package", it) }
            foregroundLabel.get()?.let { put("foreground_app", it) }
            put("self_test_active", selfTestActive.get())
            put("width", currentWidth.get())
            put("height", currentHeight.get())
            put("rotation", currentRotation.get())
            put("dpi", currentDpi.get())
            put("epoch", epoch)
        }
    }

    fun listInstalledApps(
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
            arr.put(
                JSONObject().apply {
                    put("package_name", pkg)
                    put("label", label)
                    put("user_id", 0)
                    put("blocked", false)
                    put("is_system", isSystem)
                }
            )
        }
        return JSONObject().apply {
            put("apps", arr)
            put("total", items.size)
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
                errorCode = "USER_TAKEN_OVER",
                errorMessage = "User currently holds manual control of the virtual screen",
                retryable = true,
            )
        }
        if (packageName == context.packageName) {
            return RpcResult(
                ok = false,
                errorCode = "SELF_PACKAGE_BLOCKED",
                errorMessage = "Refusing to launch Vibex inside its own virtual display",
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
            JSONObject().put("ok", false).put("error", raw)
        }
        if (!json.optBoolean("ok", false)) {
            return RpcResult(
                ok = false,
                errorCode = json.optString("error_code", "LAUNCH_FAILED"),
                errorMessage = json.optString("error", "Failed to launch app"),
            )
        }

        val label = resolveAppLabel(context, packageName)
        foregroundPackage.set(packageName)
        foregroundLabel.set(label)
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
            put("app_label", label)
            put("display_id", currentDisplayId.get())
            put("epoch", epoch)
            put("width", currentWidth.get())
            put("height", currentHeight.get())
            put("control_state", stateRef.get().wireValue)
        }
        return RpcResult(ok = true, payloadJson = out)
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

        // Refresh rotation metadata if available
        var epoch = 0L
        PrivilegeBridge.currentService()?.let { svc ->
            try {
                val meta = JSONObject(svc.displayMetaJson)
                currentRotation.set(meta.optInt("rotation", 0))
                epoch = svc.epoch
            } catch (_: Throwable) {
                // Ignore
            }
        }

        val jpegBytes = if (includeScreenshot) {
            encodeLatestFrameJpeg(maxWidth.coerceIn(240, 1080), jpegQuality.coerceIn(30, 95))
        } else {
            null
        }

        val uiNodes = if (includeUiTree) {
            VScreenAccessibilityService.instance?.dumpUiTree(displayId, 80) ?: JSONArray()
        } else {
            JSONArray()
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
            foregroundLabel.get()?.let { put("foreground_app", it) }
            put("accessibility_available", VScreenAccessibilityService.isConnected())
            put("nodes", uiNodes)
            put("ui_nodes", uiNodes)
            put("has_screenshot", jpegBytes != null)
            put("mime_type", "image/jpeg")
            put("frame_seq", seq)
            put("observed_at_ms", now)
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
                errorCode = "USER_TAKEN_OVER",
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
            ?: return RpcResult(
                ok = false,
                errorCode = "PRIVILEGE_UNAVAILABLE",
                errorMessage = "Shizuku privileged service is disconnected",
            )

        transitionState(ControlState.AI_ACTIVE)
        val currentEpoch = try {
            svc.epoch
        } catch (t: Throwable) {
            return RpcResult(ok = false, errorCode = "IPC_ERROR", errorMessage = t.message)
        }
        val expectedEpoch = request.optLong("expected_epoch", 0L)
        val epoch = if (expectedEpoch > 0L) expectedEpoch else currentEpoch

        val action = request.optString("action", "").lowercase()
        val params = request.optJSONObject("params") ?: request
        var via = "privileged_input"
        val ok = when (action) {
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
                val x1 = params.optDouble("x1", Double.NaN).toFloat()
                val y1 = params.optDouble("y1", Double.NaN).toFloat()
                val x2 = params.optDouble("x2", Double.NaN).toFloat()
                val y2 = params.optDouble("y2", Double.NaN).toFloat()
                if (x1.isNaN() || y1.isNaN() || x2.isNaN() || y2.isNaN()) {
                    return RpcResult(
                        ok = false,
                        errorCode = "INVALID_PARAMS",
                        errorMessage = "swipe requires x1, y1, x2, y2",
                    )
                }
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

        if (!ok) {
            val currentState = stateRef.get()
            if (currentState == ControlState.USER_STOPPED) {
                return RpcResult(
                    ok = false,
                    errorCode = "USER_STOPPED",
                    errorMessage = "Action cancelled because user stopped AI control",
                )
            }
            if (currentState == ControlState.USER_TAKEOVER) {
                return RpcResult(
                    ok = false,
                    errorCode = "USER_TAKEN_OVER",
                    errorMessage = "Action cancelled because user took over manual control",
                    retryable = true,
                )
            }
            return RpcResult(
                ok = false,
                errorCode = "ACTION_FAILED",
                errorMessage = "Action '$action' did not succeed on virtual display",
            )
        }

        val finalEpoch = try {
            svc.epoch
        } catch (_: Throwable) {
            epoch
        }
        val payload = JSONObject().apply {
            put("action", action)
            put("ok", true)
            put("via", via)
            put("epoch", finalEpoch)
            put("display_id", displayId)
            put("control_state", stateRef.get().wireValue)
            foregroundPackage.get()?.let { put("foreground_package", it) }
            put("opened_elsewhere", false)
        }
        return RpcResult(ok = true, payloadJson = payload)
    }

    /**
     * Immediate user takeover from overlay or fullscreen viewer.
     */
    fun userTakeover() {
        try {
            PrivilegeBridge.currentService()?.fenceAndCancel("user_takeover")
        } catch (t: Throwable) {
            Log.w(TAG, "fenceAndCancel(user_takeover) failed", t)
        }
        transitionState(ControlState.USER_TAKEOVER)
    }

    /**
     * Hands virtual-screen control back to the PC Agent.
     */
    fun returnToAi() {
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
        synchronized(this) {
            stopImageDrainLocked()
        }
        try {
            PrivilegeBridge.currentService()?.parkDisplay()
        } catch (t: Throwable) {
            Log.w(TAG, "parkDisplay failed", t)
        }
    }

    fun destroySession(reason: String = "session_end") {
        selfTestActive.set(false)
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
        foregroundLabel.set(null)
        latestFrame.set(null)
        transitionState(ControlState.IDLE)
        for (l in listeners) {
            try {
                l.onDisplayClosed(reason)
            } catch (_: Throwable) {
            }
        }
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

    private fun transitionState(newState: ControlState) {
        val prev = stateRef.getAndSet(newState)
        if (prev != newState) {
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
        val degrees = when (surfaceRotation) {
            1 -> 90f
            2 -> 180f
            3 -> 270f
            else -> return src
        }
        val m = Matrix().apply { postRotate(degrees) }
        return Bitmap.createBitmap(src, 0, 0, src.width, src.height, m, true)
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
