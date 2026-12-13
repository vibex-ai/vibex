package ai.vibex.mobile.vscreen.core

import ai.vibex.mobile.NativeHost
import ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityRecovery
import ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityService
import ai.vibex.mobile.vscreen.adb.AdbKeyStore
import ai.vibex.mobile.vscreen.adb.WirelessAdbCoordinator
import ai.vibex.mobile.vscreen.ocr.VScreenOcr
import ai.vibex.mobile.vscreen.ocr.VScreenOcrEngine
import ai.vibex.mobile.vscreen.priv.PrivilegeBridge
import ai.vibex.mobile.vscreen.ui.VScreenHandoffNotifier
import ai.vibex.mobile.vscreen.ui.VScreenOverlay
import android.Manifest
import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import rikka.shizuku.Shizuku
import java.lang.ref.WeakReference
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Event-driven JNI bridge between Rust (`vibex-mobile` Remote v2 transport &
 * `nsh` UI) and the Android Kotlin virtual-screen stack.
 *
 * Lives at application scope (initialized from both `MainActivity` and
 * `ConnectionService`) so incoming PC Agent RPCs are handled immediately even
 * while the app is backgrounded — without any Activity 200ms polling loop.
 */
object PhoneRpcDispatcher {
    private const val TAG = "VibexPhoneRpc"
    private const val NOTIF_PERMISSION_REQ_CODE = 0x5643

    private val initialized = AtomicBoolean(false)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    @Volatile
    private var appContext: Context? = null
    @Volatile
    private var activityRef: WeakReference<Activity>? = null

    private val shizukuPermissionListener = Shizuku.OnRequestPermissionResultListener { _, grantResult ->
        val ctx = appContext
        if (grantResult == PackageManager.PERMISSION_GRANTED && ctx != null) {
            scope.launch {
                PrivilegeBridge.switchToShizuku(ctx)
                emitReadinessChanged()
            }
        } else {
            emitReadinessChanged()
        }
    }

    private val shizukuBinderReceivedListener = Shizuku.OnBinderReceivedListener {
        emitReadinessChanged()
    }

    private val shizukuBinderDeadListener = Shizuku.OnBinderDeadListener {
        emitReadinessChanged()
    }

    private val engineListener = object : VScreenEngine.Listener {
        override fun onStateChanged(
            state: VScreenEngine.ControlState,
            foregroundApp: String?,
            displayId: Int,
        ) {
            val displayActive = VScreenEngine.isDisplayActiveForUi(
                displayId = displayId,
                state = state,
                selfTestActive = VScreenEngine.isSelfTestActive(),
            )
            val payload = JSONObject().apply {
                put("control_state", state.wireValue)
                put("display_active", displayActive)
                put("epoch", VScreenEngine.getEpoch())
                if (displayActive && !foregroundApp.isNullOrBlank()) {
                    put("foreground_app", foregroundApp)
                    put("foreground_app_label", foregroundApp)
                }
                if (displayActive) {
                    VScreenEngine.getForegroundPackage()?.let { put("foreground_package", it) }
                }
                if (displayId > 0) put("display_id", displayId)
            }
            safeEmitEvent("phone.control_state_changed", payload)
            syncCapabilityToRust()
        }

        override fun onDisplayClosed(reason: String) {
            val payload = JSONObject().apply {
                put("reason", reason)
                put("control_state", VScreenEngine.ControlState.IDLE.wireValue)
                put("display_active", false)
            }
            safeEmitEvent("phone.display_closed", payload)
            syncCapabilityToRust()
        }
    }

    @JvmStatic
    fun attachActivity(activity: Activity?) {
        activityRef = activity?.let { WeakReference(it) }
    }

    @JvmStatic
    fun init(context: Context) {
        val app = context.applicationContext
        appContext = app
        if (initialized.compareAndSet(false, true)) {
            VScreenOverlay.attach(app)
            ai.vibex.mobile.capsule.CapsuleOverlayController.init(app)
            VScreenEngine.addListener(engineListener)
            WirelessAdbCoordinator.init(app)
            try {
                Shizuku.addRequestPermissionResultListener(shizukuPermissionListener)
                Shizuku.addBinderReceivedListenerSticky(shizukuBinderReceivedListener)
                Shizuku.addBinderDeadListener(shizukuBinderDeadListener)
            } catch (t: Throwable) {
                Log.w(TAG, "Shizuku listener registration skipped", t)
            }
            // Quietly re-attach if the shell daemon is already running from before an app restart,
            // or re-bootstrap via local TCP ADB / paired Wireless ADB / Shizuku when phone control is enabled.
            scope.launch {
                VScreenAppPolicy.refreshCounts(app)
                val bound = PrivilegeBridge.tryRebindRunningDaemon(app)
                    ?: if (VScreenEngine.isEnabledByUser(app)) PrivilegeBridge.ensureBound(app) else null
                if (bound != null) {
                    emitReadinessChanged()
                }
            }
            // Wait briefly for a normal cold-start AccessibilityService bind; if Android left
            // Vibex stuck in mCrashedServices ("This service is malfunctioning"), self-heal.
            scheduleAccessibilityRecovery(app, delayMs = 1_200L)
        }
        try {
            NativeHost.nativeAttachPhoneBridge()
        } catch (t: Throwable) {
            Log.w(TAG, "nativeAttachPhoneBridge failed", t)
        }
        syncCapabilityToRust()
    }

    @JvmStatic
    fun onActivityResumed() {
        emitReadinessChanged()
        val ctx = appContext ?: return
        ai.vibex.mobile.capsule.CapsuleOverlayController.syncVisibility(ctx)
        if (VScreenAccessibilityRecovery.isMalfunctioning(ctx)) {
            scheduleAccessibilityRecovery(ctx, delayMs = 300L)
        }
    }

    internal fun onPrivilegeConnected() {
        emitReadinessChanged()
        val ctx = appContext ?: return
        // Give VScreenShellMain / VScreenPrivilegedService a moment to finish
        // granting WRITE_SECURE_SETTINGS before attempting accessibility recovery.
        scheduleAccessibilityRecovery(ctx, delayMs = 700L)
    }

    private fun scheduleAccessibilityRecovery(app: Context, delayMs: Long) {
        scope.launch {
            if (delayMs > 0L) delay(delayMs)
            if (VScreenAccessibilityService.isConnected()) return@launch
            if (VScreenAccessibilityRecovery.isMalfunctioning(app)) {
                VScreenAccessibilityRecovery.recoverIfNeeded(app, force = false)
            }
        }
    }

    @JvmStatic
    fun onServiceDestroyed() {
        // Keep bridge initialized if activity is still alive, only clean up
        // active display if app is being torn down without self-test.
        if (!VScreenEngine.isSelfTestActive() && VScreenEngine.getDisplayId() > 0) {
            VScreenEngine.parkSession()
        }
    }

    @JvmStatic
    fun onIncomingRpc(
        requestId: String,
        method: String,
        paramsJson: String?,
        timeoutMs: Int,
    ) {
        val ctx = appContext
        if (ctx == null) {
            sendError(requestId, "HOST_NOT_READY", "Android PhoneRpcDispatcher not initialized", true)
            return
        }

        scope.launch {
            val budget = timeoutMs.toLong().coerceIn(2_000L, 90_000L)
            val result = withTimeoutOrNull(budget) {
                dispatchMethod(ctx, method, paramsJson)
            }
            if (result == null) {
                sendError(requestId, "RPC_TIMEOUT", "Phone RPC '$method' timed out after ${budget}ms", true)
            } else if (result.ok) {
                val envelope = JSONObject().apply {
                    put("ok", true)
                    put("payload", result.payloadJson ?: JSONObject())
                }
                safeSendRpcResponse(requestId, envelope.toString(), result.jpegBytes)
            } else {
                sendError(
                    requestId,
                    result.errorCode ?: "PHONE_ERROR",
                    result.errorMessage ?: "Phone RPC '$method' failed",
                    result.retryable,
                )
            }
        }
    }

    @JvmStatic
    fun getStatusJson(): String {
        val ctx = appContext ?: return JSONObject()
            .put("api_level", Build.VERSION.SDK_INT)
            .put("api_supported", PrivilegeBridge.isApiSupported())
            .put("ready", false)
            .toString()
        val json = VScreenEngine.buildStatusJson(ctx)
        ai.vibex.mobile.capsule.CapsulePrefs.writeToStatusJson(ctx, json)
        return json.toString()
    }

    @JvmStatic
    fun handleLocalAction(action: String, arg: String?): String {
        val ctx = appContext ?: return getStatusJson()
        var includePolicies = action.startsWith("list_app_policies") ||
            action == "set_app_access_mode" ||
            action == "reset_app_policies"
        when (action) {
            "set_enabled" -> {
                val enabled = arg == "true" || arg == "1"
                VScreenEngine.setEnabledByUser(ctx, enabled)
                emitReadinessChanged()
            }

            "set_auto_mute" -> {
                val enabled = arg == "true" || arg == "1"
                VScreenEngine.setAutoMuteEnabled(ctx, enabled)
            }

            "start_wireless_adb_pairing" -> {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                    ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                ) {
                    val act = activityRef?.get()
                    if (act != null && !act.isFinishing) {
                        act.requestPermissions(
                            arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                            NOTIF_PERMISSION_REQ_CODE,
                        )
                        WirelessAdbCoordinator.setStatusMessage(
                            "Allow notifications so you can enter the 6-digit pairing code, then tap Pair again.",
                        )
                        return getStatusJson()
                    }
                }
                WirelessAdbCoordinator.startPairing(ctx, openSettings = true)
            }

            "cancel_wireless_adb_pairing" -> {
                WirelessAdbCoordinator.cancelPairing(ctx)
            }

            "connect_wireless_adb" -> {
                WirelessAdbCoordinator.connectOrBootstrapAsync(ctx, openSettingsIfMissing = true)
            }

            "enable_local_adb_tcp" -> {
                WirelessAdbCoordinator.enableOfflineLocalAdbAsync(ctx)
            }

            "open_developer_options" -> {
                WirelessAdbCoordinator.openDeveloperOptions(ctx)
            }

            "reset_wireless_adb_pairing" -> {
                AdbKeyStore.setPaired(ctx, false)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                    ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                ) {
                    val act = activityRef?.get()
                    if (act != null && !act.isFinishing) {
                        act.requestPermissions(
                            arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                            NOTIF_PERMISSION_REQ_CODE,
                        )
                        WirelessAdbCoordinator.setStatusMessage(
                            "Allow notifications so you can enter the 6-digit pairing code, then tap Pair again.",
                        )
                        return getStatusJson()
                    }
                }
                WirelessAdbCoordinator.startPairing(ctx, openSettings = true)
            }

            "request_shizuku" -> {
                if (!PrivilegeBridge.requestShizukuPermission()) {
                    // Open Shizuku app or download page if binder is not alive
                    val launch = ctx.packageManager.getLaunchIntentForPackage("moe.shizuku.privileged.api")
                    val intent = launch ?: Intent(
                        Intent.ACTION_VIEW,
                        Uri.parse("https://shizuku.rikka.app/"),
                    )
                    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    try {
                        ctx.startActivity(intent)
                    } catch (t: Throwable) {
                        Log.w(TAG, "Failed to open Shizuku", t)
                    }
                } else if (PrivilegeBridge.isShizukuGranted()) {
                    scope.launch {
                        PrivilegeBridge.switchToShizuku(ctx)
                        emitReadinessChanged()
                    }
                }
                emitReadinessChanged()
            }

            "open_overlay_settings" -> {
                val intent = Intent(
                    Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                    Uri.parse("package:${ctx.packageName}"),
                ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                try {
                    ctx.startActivity(intent)
                } catch (t: Throwable) {
                    Log.w(TAG, "Failed to open overlay settings", t)
                }
            }

            "open_a11y_settings" -> {
                if (VScreenAccessibilityRecovery.isMalfunctioning(ctx) &&
                    AdbKeyStore.hasWriteSecureSettings(ctx)
                ) {
                    scope.launch {
                        val recovered = VScreenAccessibilityRecovery.recoverIfNeeded(ctx, force = true)
                        emitReadinessChanged()
                        if (!recovered) {
                            openAccessibilitySettings(ctx)
                        }
                    }
                } else {
                    openAccessibilitySettings(ctx)
                }
            }

            "open_battery_settings" -> {
                val intent = Intent(
                    Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                    Uri.parse("package:${ctx.packageName}"),
                ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                try {
                    ctx.startActivity(intent)
                } catch (_: Throwable) {
                    val fallback = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    try {
                        ctx.startActivity(fallback)
                    } catch (t: Throwable) {
                        Log.w(TAG, "Failed to open battery settings", t)
                    }
                }
            }

            "open_app_keepalive_settings" -> {
                openAppKeepaliveSettings(ctx)
            }

            "start_self_test" -> {
                scope.launch {
                    val res = VScreenEngine.startLocalSelfTest(ctx)
                    if (res.ok) {
                        VScreenOverlay.show(ctx)
                    } else {
                        Log.w(TAG, "Self test failed: ${res.errorMessage}")
                    }
                    emitReadinessChanged()
                }
            }

            "stop_self_test" -> {
                VScreenEngine.stopLocalSelfTest()
                emitReadinessChanged()
            }

            "cancel_handoff" -> {
                VScreenHandoffNotifier.cancel(ctx)
            }

            "stop_ai" -> {
                VScreenEngine.userStop("mobile_ui_emergency_stop")
            }

            "end_remote_session" -> {
                VScreenHandoffNotifier.cancel(ctx)
                if (!VScreenEngine.isSelfTestActive()) {
                    VScreenEngine.destroySession("transport_detached")
                }
            }

            "stop_stream" -> {
                VScreenEngine.streamStop()
            }

            "set_app_access_mode" -> {
                val parts = (arg ?: "").split('|', limit = 2)
                if (parts.size == 2) {
                    VScreenAppPolicy.setAccessMode(ctx, parts[0], parts[1])
                }
            }

            "reset_app_policies" -> {
                VScreenAppPolicy.resetOverrides(ctx)
            }

            "return_to_ai" -> {
                VScreenEngine.requestReturnToAi(ctx)
            }

            "open_overlay" -> {
                if (VScreenEngine.isDisplayActiveForUi()) {
                    VScreenOverlay.show(ctx)
                }
            }

            "open_fullscreen" -> {
                if (VScreenEngine.isDisplayActiveForUi()) {
                    VScreenOverlay.openFullscreen(ctx)
                }
            }

            "set_capsule_enabled" -> {
                val enabled = arg == "true" || arg == "1"
                ai.vibex.mobile.capsule.CapsulePrefs.setEnabled(ctx, enabled)
                if (enabled && !ai.vibex.mobile.capsule.CapsuleOverlayController.canRenderOverlay(ctx)) {
                    try {
                        ctx.startActivity(
                            ai.vibex.mobile.capsule.CapsuleOverlayController.overlayPermissionIntent(ctx),
                        )
                    } catch (t: Throwable) {
                        Log.w(TAG, "Failed to open overlay permission settings", t)
                    }
                }
                ai.vibex.mobile.capsule.CapsuleOverlayController.syncVisibility(ctx)
            }

            "set_capsule_auto_dock" -> {
                val enabled = arg == "true" || arg == "1"
                ai.vibex.mobile.capsule.CapsulePrefs.setAutoDockEdge(ctx, enabled)
                ai.vibex.mobile.capsule.CapsuleOverlayController.syncVisibility(ctx)
            }

            "set_capsule_hide_fullscreen" -> {
                val enabled = arg == "true" || arg == "1"
                ai.vibex.mobile.capsule.CapsulePrefs.setHideInFullscreen(ctx, enabled)
                ai.vibex.mobile.capsule.CapsuleOverlayController.syncVisibility(ctx)
            }

            "set_capsule_quick_tile" -> {
                val enabled = arg == "true" || arg == "1"
                ai.vibex.mobile.capsule.CapsulePrefs.setQuickTileEnabled(ctx, enabled)
            }

            "trigger_ask_screen" -> {
                ai.vibex.mobile.capsule.CapsuleOverlayController.triggerAskScreen(
                    ctx,
                    arg == "annotate",
                )
            }

            "list_app_policies" -> {
                VScreenAppPolicy.refreshCounts(ctx)
            }

            "refresh_status" -> {
                PrivilegeBridge.isRootAvailable(forceRefresh = true)
                WirelessAdbCoordinator.refreshLocalAdbStateAsync(ctx)
                scope.launch {
                    val bound = PrivilegeBridge.tryRebindRunningDaemon(ctx)
                        ?: if (VScreenEngine.isEnabledByUser(ctx)) PrivilegeBridge.ensureBound(ctx) else null
                    if (bound != null) {
                        WirelessAdbCoordinator.setStatusMessage(null)
                    }
                    if (VScreenAccessibilityRecovery.isMalfunctioning(ctx)) {
                        VScreenAccessibilityRecovery.recoverIfNeeded(ctx, force = true)
                    }
                    emitReadinessChanged()
                }
                emitReadinessChanged()
            }
        }
        if (!includePolicies) {
            return getStatusJson()
        }
        val status = VScreenEngine.buildStatusJson(ctx)
        ai.vibex.mobile.capsule.CapsulePrefs.writeToStatusJson(ctx, status)
        return try {
            val policies = VScreenAppPolicy.listPoliciesJson(ctx)
            status.put("app_policies", policies.optJSONArray("apps") ?: org.json.JSONArray())
            status.put("blocked_app_count", policies.optInt("blocked_count", 0))
            status.put("read_only_app_count", policies.optInt("read_only_count", 0))
            status.toString()
        } catch (t: Throwable) {
            Log.w(TAG, "listPoliciesJson failed", t)
            status.toString()
        }
    }

    @JvmStatic
    fun stopAiFromNotification() {
        VScreenEngine.userStop("notification_stop_action")
    }

    private suspend fun dispatchMethod(
        ctx: Context,
        method: String,
        paramsJson: String?,
    ): VScreenEngine.RpcResult {
        val params = try {
            if (paramsJson.isNullOrBlank()) JSONObject() else JSONObject(paramsJson)
        } catch (_: Throwable) {
            JSONObject()
        }

        return when (method) {
            "device.phone.status" -> {
                VScreenEngine.RpcResult(ok = true, payloadJson = VScreenEngine.buildStatusJson(ctx))
            }

            "device.phone.list_apps" -> {
                val filter = params.optString("query", params.optString("filter", "")).ifBlank { null }
                val includeSystem = params.optBoolean("include_system", false)
                val limit = params.optInt("limit", 120)
                VScreenEngine.RpcResult(
                    ok = true,
                    payloadJson = VScreenEngine.listInstalledApps(ctx, filter, includeSystem, limit),
                )
            }

            "device.phone.launch_app" -> {
                val pkg = params.optString("package_name", "").trim()
                if (pkg.isEmpty()) {
                    return VScreenEngine.RpcResult(
                        ok = false,
                        errorCode = "INVALID_PARAMS",
                        errorMessage = "launch_app requires package_name",
                    )
                }
                val userId = params.optInt("user_id", 0)
                val muteOverride = if (params.has("mute_audio")) params.optBoolean("mute_audio") else null
                val res = VScreenEngine.launchApp(ctx, pkg, userId, muteOverride)
                if (res.ok) {
                    VScreenOverlay.show(ctx)
                }
                res
            }

            "device.phone.take_user_app" -> {
                val muteOverride = if (params.has("mute_audio")) params.optBoolean("mute_audio") else null
                val res = VScreenEngine.takeUserApp(ctx, muteOverride)
                if (res.ok) {
                    VScreenOverlay.show(ctx)
                }
                res
            }

            "device.phone.present_to_user" -> {
                val restoreAudio = params.optBoolean("restore_audio", true)
                val parkDisplay = params.optBoolean("park_display", true)
                val res = VScreenEngine.presentToUser(ctx, restoreAudio, parkDisplay)
                if (res.ok) {
                    VScreenOverlay.hide()
                }
                res
            }

            "device.phone.observe" -> {
                val includeScreenshot = params.optBoolean("include_screenshot", true)
                val includeUiTree = params.optBoolean(
                    "include_a11y_tree",
                    params.optBoolean("include_ui_tree", true),
                )
                val maxWidth = params.optInt("max_width", 720)
                val jpegQuality = params.optInt("jpeg_quality", 70)
                val waitStableMs = params.optLong("wait_stable_ms", 350L)
                VScreenEngine.observe(
                    context = ctx,
                    includeScreenshot = includeScreenshot,
                    includeUiTree = includeUiTree,
                    maxWidth = maxWidth,
                    jpegQuality = jpegQuality,
                    waitStableMs = waitStableMs,
                )
            }

            "device.phone.stream_start" -> {
                VScreenEngine.streamStart(
                    context = ctx,
                    fps = params.optInt("fps", 5),
                    maxWidth = params.optInt("max_width", 480),
                    jpegQuality = params.optInt("jpeg_quality", 55),
                    skipUnchanged = if (params.has("skip_unchanged")) {
                        params.optBoolean("skip_unchanged", true)
                    } else {
                        true
                    },
                )
            }

            "device.phone.stream_stop" -> VScreenEngine.streamStop()

            "device.phone.ocr_status" -> {
                val downloaded = VScreenOcr.isModelDownloaded(ctx)
                VScreenEngine.RpcResult(
                    ok = true,
                    payloadJson = JSONObject().apply {
                        put("ok", true)
                        put("engine_linked", VScreenOcrEngine.isAvailable())
                        put("model_downloaded", downloaded)
                        put(
                            "sparse_tree_threshold",
                            VScreenOcr.SPARSE_TREE_NODE_THRESHOLD,
                        )
                    },
                )
            }

            "device.phone.ocr_install" -> {
                // The model is data the reader supplies: the app ships no
                // recognizer, so there is nothing to fetch without being asked.
                val sourcePath = params.optString("model_path", "").trim()
                if (sourcePath.isEmpty()) {
                    VScreenEngine.RpcResult(
                        ok = false,
                        errorCode = "INVALID_PARAMS",
                        errorMessage = "ocr_install requires model_path",
                    )
                } else {
                    val adopted = VScreenOcr.adoptModel(ctx, java.io.File(sourcePath))
                    VScreenEngine.RpcResult(
                        ok = adopted,
                        payloadJson = JSONObject().apply {
                            put("ok", adopted)
                            put("model_downloaded", adopted)
                            put("engine_linked", VScreenOcrEngine.isAvailable())
                        },
                        errorCode = if (adopted) null else "OCR_MODEL_REJECTED",
                        errorMessage = if (adopted) null else "the model file could not be read",
                    )
                }
            }

            "device.phone.ocr_remove" -> {
                VScreenOcr.removeModel(ctx)
                VScreenEngine.RpcResult(
                    ok = true,
                    payloadJson = JSONObject().apply {
                        put("ok", true)
                        put("model_downloaded", false)
                        put("engine_linked", VScreenOcrEngine.isAvailable())
                    },
                )
            }

            "device.phone.act" -> {
                VScreenEngine.act(ctx, params)
            }

            "device.phone.handoff" -> {
                val direction = params.optString("direction", "to_user").trim().lowercase()
                if (direction != "to_user" && direction != "from_user") {
                    return VScreenEngine.RpcResult(
                        ok = false,
                        errorCode = "INVALID_PARAMS",
                        errorMessage = "handoff requires direction `to_user` or `from_user`",
                    )
                }
                val reason = params.optString("reason", "").trim()
                    .ifBlank { "manual_step" }
                val moveToMain = if (params.has("move_to_main")) {
                    params.optBoolean("move_to_main", true)
                } else {
                    direction == "to_user"
                }
                VScreenEngine.handoff(ctx, direction, reason, moveToMain)
            }

            "device.phone.app_policy_list" -> {
                val policies = VScreenAppPolicy.listPoliciesJson(ctx)
                VScreenEngine.RpcResult(
                    ok = true,
                    payloadJson = JSONObject()
                        .put("apps", policies.optJSONArray("apps") ?: org.json.JSONArray())
                        .put("blocked_count", policies.optInt("blocked_count", 0))
                        .put("read_only_count", policies.optInt("read_only_count", 0))
                        .put("total", policies.optInt("total", 0)),
                )
            }

            "device.phone.app_policy_set" -> {
                val pkg = params.optString("package_name", "").trim()
                val mode = params.optString("access_mode", "").trim()
                if (pkg.isEmpty() || mode.isEmpty()) {
                    return VScreenEngine.RpcResult(
                        ok = false,
                        errorCode = "INVALID_PARAMS",
                        errorMessage = "app_policy_set requires package_name and access_mode",
                    )
                }
                val applied = VScreenAppPolicy.setAccessMode(ctx, pkg, mode)
                if (!applied) {
                    return VScreenEngine.RpcResult(
                        ok = false,
                        errorCode = "APP_BLOCKED",
                        errorMessage = "Package $pkg cannot be re-policied (self package or invalid mode)",
                    )
                }
                VScreenEngine.RpcResult(
                    ok = true,
                    payloadJson = JSONObject().put("package_name", pkg).put("access_mode", mode),
                )
            }

            "device.phone.app_policy_reset" -> {
                VScreenAppPolicy.resetOverrides(ctx)
                VScreenEngine.RpcResult(ok = true, payloadJson = JSONObject().put("ok", true))
            }

            "device.phone.session_end" -> {
                val closeDisplay = params.optBoolean(
                    "close_display",
                    params.optString("mode", "park").equals("destroy", ignoreCase = true),
                )
                val restoreAudio = params.optBoolean("restore_audio", true)
                val reason = params.optString("reason", "agent_session_end")
                val restoredPackages = if (restoreAudio) {
                    val raw = try {
                        PrivilegeBridge.currentService()?.restoreAllMutedAudioJson()
                    } catch (_: Throwable) {
                        null
                    }
                    extractRestoredAudioPackages(raw)
                } else {
                    org.json.JSONArray()
                }
                VScreenHandoffNotifier.cancel(ctx)
                if (closeDisplay) {
                    VScreenEngine.destroySession(reason)
                } else {
                    VScreenEngine.parkSession()
                }
                VScreenEngine.RpcResult(
                    ok = true,
                    payloadJson = JSONObject()
                        .put("parked", !closeDisplay)
                        .put("restored_audio_packages", restoredPackages)
                        .put("control_state", VScreenEngine.getControlState().wireValue)
                        .put("display_active", false),
                )
            }

            else -> VScreenEngine.RpcResult(
                ok = false,
                errorCode = "UNKNOWN_METHOD",
                errorMessage = "Unsupported phone RPC method: $method",
            )
        }
    }

    internal fun shouldSuppressTransientUnreadyEvent(
        statusReady: Boolean,
        enabledByUser: Boolean,
        capabilityPreservedDuringRecovery: Boolean,
    ): Boolean = !statusReady && enabledByUser && capabilityPreservedDuringRecovery

    @JvmStatic
    fun emitReadinessChanged() {
        val ctx = appContext ?: return
        val status = VScreenEngine.buildStatusJson(ctx)
        val suppress = shouldSuppressTransientUnreadyEvent(
            statusReady = status.optBoolean("ready", false),
            enabledByUser = status.optBoolean("enabled_by_user", false),
            capabilityPreservedDuringRecovery = WirelessAdbCoordinator.isCapabilityPreservedDuringRecovery(),
        )
        if (!suppress) {
            safeEmitEvent("phone.readiness_changed", status)
        }
        syncCapabilityToRust()
    }

    private fun syncCapabilityToRust() {
        val ctx = appContext ?: return
        val capable = VScreenEngine.isCapableAndReady(ctx) ||
            (
                PrivilegeBridge.isApiSupported() &&
                    VScreenEngine.isEnabledByUser(ctx) &&
                    WirelessAdbCoordinator.isCapabilityPreservedDuringRecovery()
                )
        try {
            NativeHost.nativeSetPhoneVScreenCapable(capable)
        } catch (_: Throwable) {
        }
    }

    internal fun extractRestoredAudioPackages(rawJson: String?): org.json.JSONArray {
        val restoredPackages = org.json.JSONArray()
        if (rawJson.isNullOrBlank()) return restoredPackages
        try {
            val parsed = JSONObject(rawJson)
            val arr = parsed.optJSONArray("restored_audio_packages")
                ?: parsed.optJSONArray("restored")
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val pkg = arr.optString(i, "").trim()
                    if (pkg.isNotEmpty()) {
                        restoredPackages.put(pkg)
                    }
                }
            }
        } catch (_: Throwable) {
        }
        return restoredPackages
    }

    private fun sendError(requestId: String, code: String, message: String, retryable: Boolean) {
        val envelope = JSONObject().apply {
            put("ok", false)
            put("error_code", code)
            put("error_message", message)
            put("retryable", retryable)
        }
        safeSendRpcResponse(requestId, envelope.toString(), null)
    }

    private fun safeSendRpcResponse(requestId: String, json: String, jpegBytes: ByteArray?) {
        try {
            NativeHost.nativeOnPhoneRpcResponse(requestId, json, jpegBytes)
        } catch (t: Throwable) {
            Log.e(TAG, "nativeOnPhoneRpcResponse failed for $requestId", t)
        }
    }

    private fun openAccessibilitySettings(ctx: Context) {
        val launcher = activityRef?.get()?.takeUnless { it.isFinishing } ?: ctx
        val intent = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
        if (launcher !is Activity) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        try {
            launcher.startActivity(intent)
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to open accessibility settings", t)
        }
    }

    internal data class AppKeepaliveTarget(
        val componentPackage: String? = null,
        val componentClass: String? = null,
        val action: String? = null,
        val dataUri: String? = null,
        val stringExtras: Map<String, String> = emptyMap(),
        val intExtras: Map<String, Int> = emptyMap(),
    )

    internal fun buildAppKeepaliveTargets(
        manufacturer: String,
        brand: String,
        packageName: String,
        appLabel: String,
        uid: Int,
    ): List<AppKeepaliveTarget> {
        val oem = "${manufacturer.lowercase(Locale.ROOT)} ${brand.lowercase(Locale.ROOT)}"
        val targets = ArrayList<AppKeepaliveTarget>(4)

        when {
            oem.contains("oneplus") || oem.contains("oppo") || oem.contains("realme") || oem.contains("oplus") -> {
                val extras = mapOf(
                    "pkg_name" to packageName,
                    "package_name" to packageName,
                    "app_name" to appLabel,
                    "label" to appLabel,
                )
                val intExtras = mapOf("uid" to uid)
                targets.add(
                    AppKeepaliveTarget(
                        componentPackage = "com.oplus.battery",
                        componentClass = "com.oplus.powermanager.fuelgaue.PowerUsageModelActivity",
                        stringExtras = extras,
                        intExtras = intExtras,
                    ),
                )
                targets.add(
                    AppKeepaliveTarget(
                        componentPackage = "com.coloros.oppoguardelf",
                        componentClass = "com.coloros.powermanager.fuelgaue.PowerUsageModelActivity",
                        stringExtras = extras,
                        intExtras = intExtras,
                    ),
                )
            }

            oem.contains("xiaomi") || oem.contains("redmi") || oem.contains("poco") -> {
                targets.add(
                    AppKeepaliveTarget(
                        componentPackage = "com.miui.powerkeeper",
                        componentClass = "com.miui.powerkeeper.ui.HiddenAppsConfigActivity",
                        stringExtras = mapOf(
                            "package_name" to packageName,
                            "package_label" to appLabel,
                        ),
                    ),
                )
            }

            oem.contains("huawei") || oem.contains("honor") -> {
                if (oem.contains("honor")) {
                    targets.add(
                        AppKeepaliveTarget(
                            componentPackage = "com.hihonor.systemmanager",
                            componentClass = "com.hihonor.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
                        ),
                    )
                }
                targets.add(
                    AppKeepaliveTarget(
                        componentPackage = "com.huawei.systemmanager",
                        componentClass = "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
                    ),
                )
                targets.add(
                    AppKeepaliveTarget(
                        componentPackage = "com.huawei.systemmanager",
                        componentClass = "com.huawei.systemmanager.optimize.process.ProtectActivity",
                    ),
                )
            }

            oem.contains("vivo") || oem.contains("iqoo") -> {
                targets.add(
                    AppKeepaliveTarget(
                        componentPackage = "com.iqoo.powersaving",
                        componentClass = "com.iqoo.powersaving.PowerSavingManagerActivity",
                    ),
                )
                targets.add(
                    AppKeepaliveTarget(
                        componentPackage = "com.vivo.abe",
                        componentClass = "com.vivo.applicationbehaviorengine.ui.ExcessivePowerManagerActivity",
                    ),
                )
            }

            oem.contains("meizu") -> {
                targets.add(
                    AppKeepaliveTarget(
                        componentPackage = "com.meizu.safe",
                        componentClass = "com.meizu.safe.powerui.PowerAppPermissionActivity",
                    ),
                )
            }
        }

        // Universal fallback for all Android devices (Samsung, Pixel, Sony, Nothing, or
        // any OEM firmware where the direct power-management activity is non-exported):
        // opens Settings -> Apps -> Vibex so the user can tap Battery / Power management.
        targets.add(
            AppKeepaliveTarget(
                action = "android.settings.APPLICATION_DETAILS_SETTINGS",
                dataUri = "package:$packageName",
            ),
        )
        return targets
    }

    private fun openAppKeepaliveSettings(ctx: Context) {
        val launcher = activityRef?.get()?.takeUnless { it.isFinishing } ?: ctx
        val appInfo = ctx.applicationInfo
        val appLabel = try {
            ctx.packageManager.getApplicationLabel(appInfo).toString().ifBlank { "Vibex" }
        } catch (_: Throwable) {
            "Vibex"
        }
        val targets = buildAppKeepaliveTargets(
            manufacturer = Build.MANUFACTURER ?: "",
            brand = Build.BRAND ?: "",
            packageName = ctx.packageName,
            appLabel = appLabel,
            uid = appInfo.uid,
        )
        for (target in targets) {
            val intent = Intent().apply {
                if (target.action != null) {
                    action = target.action
                }
                if (target.componentPackage != null && target.componentClass != null) {
                    component = ComponentName(target.componentPackage, target.componentClass)
                }
                if (target.dataUri != null) {
                    data = Uri.parse(target.dataUri)
                }
                for ((k, v) in target.stringExtras) {
                    putExtra(k, v)
                }
                for ((k, v) in target.intExtras) {
                    putExtra(k, v)
                }
                if (launcher !is Activity) {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
            }
            try {
                launcher.startActivity(intent)
                return
            } catch (t: Throwable) {
                Log.d(
                    TAG,
                    "App keepalive target unavailable (${target.componentClass ?: target.action}): ${t.message}",
                )
            }
        }
        Log.w(TAG, "Failed to open any app keepalive settings target")
    }

    private fun safeEmitEvent(kind: String, payload: JSONObject) {
        try {
            NativeHost.nativeOnPhoneDeviceEvent(kind, payload.toString())
        } catch (t: Throwable) {
            Log.w(TAG, "nativeOnPhoneDeviceEvent($kind) failed", t)
        }
    }
}
