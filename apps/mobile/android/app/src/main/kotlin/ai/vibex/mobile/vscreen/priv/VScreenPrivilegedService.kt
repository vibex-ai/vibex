package ai.vibex.mobile.vscreen.priv

import ai.vibex.mobile.vscreen.IVScreenPrivileged
import android.annotation.SuppressLint
import android.app.ActivityOptions
import android.content.ClipData
import android.content.ClipDescription
import android.content.Context
import android.content.Intent
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.os.Binder
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.PersistableBundle
import android.os.Process
import android.os.SystemClock
import android.util.Log
import android.view.InputDevice
import android.view.InputEvent
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.Surface
import org.json.JSONArray
import org.json.JSONObject
import org.lsposed.hiddenapibypass.HiddenApiBypass
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Shizuku UserService running at uid=2000 (shell) that owns the isolated Android
 * VirtualDisplay, display-scoped input injection, InputFence epoch cancellation,
 * privileged clipboard text entry, and persistent AudioMuteLedger.
 *
 * Security invariants:
 * - Every Binder entry point enforces `Binder.getCallingUid() == vibexAppUid`.
 * - Every touch/key injection enforces `displayId > 0` (hard display-0 lock).
 * - Vibex itself (`ai.vibex.mobile`) is never allowed on the virtual display.
 */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi")
class VScreenPrivilegedService(private val context: Context) : IVScreenPrivileged.Stub() {

    companion object {
        private const val TAG = "VibexVScreenSvc"
        private const val VIBEX_PACKAGE = "ai.vibex.mobile"
        private const val DISPLAY_NAME = "VibexVScreen"
        private const val LEDGER_PATH = "/data/local/tmp/vibex_vscreen_audio_mute.ledger"

        // Hidden VirtualDisplay flags (Android 11 - 17 progressive ladder)
        private const val FLAG_SUPPORTS_TOUCH = 1 shl 6
        private const val FLAG_ROTATES_WITH_CONTENT = 1 shl 7
        private const val FLAG_DESTROY_CONTENT_ON_REMOVAL = 1 shl 8
        private const val FLAG_TRUSTED = 1 shl 10
        private const val FLAG_OWN_DISPLAY_GROUP = 1 shl 11
        private const val FLAG_ALWAYS_UNLOCKED = 1 shl 12
        private const val FLAG_TOUCH_FEEDBACK_DISABLED = 1 shl 13
        private const val FLAG_OWN_FOCUS = 1 shl 14
        private const val FLAG_DEVICE_DISPLAY_GROUP = 1 shl 15
        private const val FLAG_STEAL_TOP_FOCUS_DISABLED = 1 shl 16

        // InputManager.INJECT_INPUT_EVENT_MODE_WAIT_FOR_RESULT = 2
        private const val INJECT_MODE_WAIT_FOR_RESULT = 2
        // WindowManager.DISPLAY_IME_POLICY_HIDE = 2
        private const val DISPLAY_IME_POLICY_HIDE = 2
        // MotionEvent.FLAG_CANCELED = 0x20
        private const val MOTION_FLAG_CANCELED = 0x20

        // PowerManager constants for display-scoped PowerGroup wake/keep-alive (never targets display 0)
        private const val WAKE_REASON_APPLICATION = 2
        private const val USER_ACTIVITY_EVENT_OTHER = 0
        private const val USER_ACTIVITY_EVENT_BUTTON = 1
        private const val USER_ACTIVITY_EVENT_TOUCH = 2
        private const val SCREEN_DIM_WAKE_LOCK = 0x00000006
        private const val ACQUIRE_CAUSES_WAKEUP = 0x10000000
        private const val INTERACTIVE_WAIT_TIMEOUT_MS = 240L
        private const val INTERACTIVE_POLL_INTERVAL_MS = 15L
        private const val INTERACTIVE_SETTLE_MS = 25L
        private const val USER_ACTIVITY_THROTTLE_MS = 1_000L

        private val PACKAGE_NAME_REGEX = Regex("^[a-zA-Z][a-zA-Z0-9_]*(\\.[a-zA-Z0-9_]+)+$")
        private val COMPONENT_CLASS_REGEX = Regex("^\\.?[a-zA-Z0-9_.$]+$")

        /**
         * Strict Android package name validator. Rejects whitespace, quotes, shell
         * metacharacters, and malformed single-segment identifiers.
         */
        internal fun isValidPackageName(pkg: String): Boolean {
            if (pkg.isEmpty() || pkg.length > 255) return false
            return PACKAGE_NAME_REGEX.matches(pkg)
        }

        /**
         * Strict Android `pkg/class` component validator.
         */
        internal fun isValidComponentName(component: String): Boolean {
            val slash = component.indexOf('/')
            if (slash <= 0 || slash >= component.length - 1) return false
            if (component.indexOf('/', slash + 1) >= 0) return false
            val pkg = component.substring(0, slash)
            val cls = component.substring(slash + 1)
            return isValidPackageName(pkg) && COMPONENT_CLASS_REGEX.matches(cls)
        }
    }

    private val vibexAppUid: Int = resolveVibexUid(context)
    private val epoch = AtomicLong(1L)
    private val mutedPackages = ConcurrentHashMap.newKeySet<String>()
    private val displayLock = Any()
    private val powerWakeLockGuard = Any()

    @Volatile
    private var virtualDisplay: VirtualDisplay? = null

    @Volatile
    private var currentDisplayId: Int = -1

    @Volatile
    private var displayWidth: Int = 720

    @Volatile
    private var displayHeight: Int = 1600

    @Volatile
    private var lastTouchX: Float = 0f

    @Volatile
    private var lastTouchY: Float = 0f

    @Volatile
    private var lastDownTime: Long = 0L

    @Volatile
    private var touchActive: Boolean = false

    @Volatile
    private var cachedPowerService: Any? = null

    @Volatile
    private var lastUserActivityMs: Long = 0L

    private var displayWakeLockToken: IBinder? = null
    private var displayWakeLockDisplayId: Int = -1

    init {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            try {
                HiddenApiBypass.addHiddenApiExemptions("")
            } catch (t: Throwable) {
                Log.w(TAG, "HiddenApiBypass exemption init failed", t)
            }
        }
        // Recover any muted audio left behind by an earlier crash.
        loadAudioLedger()
        if (mutedPackages.isNotEmpty()) {
            restoreAllMutedAudioInternal()
        }
        // Best-effort grant WRITE_SECURE_SETTINGS so the host app can auto-recover
        // Wireless Debugging and malfunctioning AccessibilityService bindings in both
        // Wireless ADB and Shizuku privilege modes.
        Thread(
            { ensureWriteSecureSettingsGranted() },
            "vibex-priv-grant-secure",
        ).apply {
            isDaemon = true
            start()
        }
    }

    private fun ensureWriteSecureSettingsGranted() {
        try {
            val alreadyGranted = context.packageManager.checkPermission(
                android.Manifest.permission.WRITE_SECURE_SETTINGS,
                VIBEX_PACKAGE,
            ) == android.content.pm.PackageManager.PERMISSION_GRANTED
            if (alreadyGranted) return
            val out = execCommand(
                listOf("pm", "grant", VIBEX_PACKAGE, "android.permission.WRITE_SECURE_SETTINGS"),
            )?.trim().orEmpty()
            if (out.isEmpty()) {
                Log.i(TAG, "Granted WRITE_SECURE_SETTINGS to $VIBEX_PACKAGE")
            } else {
                Log.w(TAG, "pm grant WRITE_SECURE_SETTINGS output: $out")
            }
        } catch (t: Throwable) {
            Log.w(TAG, "ensureWriteSecureSettingsGranted skipped: ${t.message}")
        }
    }

    private fun resolveVibexUid(ctx: Context): Int {
        return try {
            ctx.packageManager.getApplicationInfo(VIBEX_PACKAGE, 0).uid
        } catch (_: Throwable) {
            ctx.applicationInfo.uid
        }
    }

    private fun enforceCallerUid() {
        val caller = Binder.getCallingUid()
        if (caller != vibexAppUid && caller != Process.myUid() && caller != 0) {
            throw SecurityException("Unauthorized caller UID $caller (expected $vibexAppUid)")
        }
    }

    override fun destroy() {
        enforceCallerUid()
        restoreAllMutedAudioInternal()
        destroyDisplayInternal()
        System.exit(0)
    }

    override fun createOrAttachDisplay(surface: Surface?, width: Int, height: Int, dpi: Int): Int {
        enforceCallerUid()
        synchronized(displayLock) {
            val safeW = width.coerceIn(360, 1440)
            val safeH = height.coerceIn(640, 3200)
            val safeDpi = dpi.coerceIn(160, 560)
            val existing = virtualDisplay
            if (existing != null && currentDisplayId > 0) {
                if (surface != null) {
                    existing.surface = surface
                }
                if (displayWidth != safeW || displayHeight != safeH) {
                    existing.resize(safeW, safeH, safeDpi)
                    displayWidth = safeW
                    displayHeight = safeH
                }
                if (surface != null) {
                    ensureVirtualDisplayInteractive(currentDisplayId, USER_ACTIVITY_EVENT_OTHER)
                }
                return currentDisplayId
            }

            val dm = context.getSystemService(Context.DISPLAY_SERVICE) as DisplayManager
            val baseFlags = DisplayManager.VIRTUAL_DISPLAY_FLAG_PUBLIC or
                DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY or
                FLAG_SUPPORTS_TOUCH or
                FLAG_ROTATES_WITH_CONTENT or
                FLAG_DESTROY_CONTENT_ON_REMOVAL

            val candidates = buildFlagLadder(baseFlags)
            var created: VirtualDisplay? = null
            for (flags in candidates) {
                try {
                    created = dm.createVirtualDisplay(DISPLAY_NAME, safeW, safeH, safeDpi, surface, flags)
                    if (created != null) {
                        Log.i(TAG, "Created VirtualDisplay id=${created.display.displayId} flags=0x${flags.toString(16)}")
                        break
                    }
                } catch (t: Throwable) {
                    Log.w(TAG, "createVirtualDisplay rejected flags=0x${flags.toString(16)}: ${t.message}")
                }
            }
            if (created == null) {
                return -1
            }
            virtualDisplay = created
            currentDisplayId = created.display.displayId
            displayWidth = safeW
            displayHeight = safeH
            hideImeOnDisplay(currentDisplayId)
            ensureVirtualDisplayInteractive(currentDisplayId, USER_ACTIVITY_EVENT_OTHER)
            return currentDisplayId
        }
    }

    private fun buildFlagLadder(baseFlags: Int): List<Int> {
        val list = mutableListOf<Int>()
        val api33 = FLAG_TRUSTED or FLAG_OWN_DISPLAY_GROUP or FLAG_ALWAYS_UNLOCKED or FLAG_TOUCH_FEEDBACK_DISABLED
        val api34 = FLAG_OWN_FOCUS or FLAG_DEVICE_DISPLAY_GROUP or FLAG_STEAL_TOP_FOCUS_DISABLED
        if (Build.VERSION.SDK_INT >= 34) {
            list += baseFlags or api33 or api34
            list += baseFlags or api33 or FLAG_OWN_FOCUS or FLAG_STEAL_TOP_FOCUS_DISABLED
        }
        if (Build.VERSION.SDK_INT >= 33) {
            list += baseFlags or api33
            list += baseFlags or FLAG_TRUSTED or FLAG_ALWAYS_UNLOCKED
        }
        list += baseFlags or FLAG_TRUSTED
        list += baseFlags
        list += DisplayManager.VIRTUAL_DISPLAY_FLAG_PUBLIC or DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY
        return list.distinct()
    }

    private fun hideImeOnDisplay(displayId: Int) {
        if (displayId <= 0) return
        try {
            val wmGlobal = Class.forName("android.view.WindowManagerGlobal")
            val wmService = wmGlobal.getMethod("getWindowManagerService").invoke(null) ?: return
            val method = wmService.javaClass.getMethod(
                "setDisplayImePolicy",
                Int::class.javaPrimitiveType,
                Int::class.javaPrimitiveType,
            )
            method.invoke(wmService, displayId, DISPLAY_IME_POLICY_HIDE)
        } catch (t: Throwable) {
            Log.d(TAG, "setDisplayImePolicy unavailable on API ${Build.VERSION.SDK_INT}: ${t.message}")
        }
    }

    override fun parkDisplay() {
        enforceCallerUid()
        synchronized(displayLock) {
            virtualDisplay?.surface = null
            releaseDisplayWakeLock()
        }
    }

    override fun destroyDisplay() {
        enforceCallerUid()
        destroyDisplayInternal()
    }

    private fun destroyDisplayInternal() {
        synchronized(displayLock) {
            releaseDisplayWakeLock()
            try {
                virtualDisplay?.release()
            } catch (_: Throwable) {
            }
            virtualDisplay = null
            currentDisplayId = -1
        }
    }

    override fun getDisplayId(): Int {
        enforceCallerUid()
        return currentDisplayId
    }

    override fun getDisplayMetaJson(): String {
        enforceCallerUid()
        val id = currentDisplayId
        val rotation = try {
            virtualDisplay?.display?.rotation ?: 0
        } catch (_: Throwable) {
            0
        }
        val (fgPkg, fgAct) = queryTopAppOnDisplay(id)
        return JSONObject()
            .put("display_id", id)
            .put("display_active", id > 0)
            .put("width", displayWidth)
            .put("height", displayHeight)
            .put("rotation", rotation * 90)
            .put("foreground_package", fgPkg ?: JSONObject.NULL)
            .put("foreground_activity", fgAct ?: JSONObject.NULL)
            .put("epoch", epoch.get())
            .toString()
    }

    override fun launchAppOnDisplayJson(packageName: String, userId: Int, muteAudio: Boolean): String {
        enforceCallerUid()
        val pkg = packageName.trim()
        if (!isValidPackageName(pkg) || pkg == VIBEX_PACKAGE) {
            return JSONObject()
                .put("ok", false)
                .put("code", if (pkg == VIBEX_PACKAGE) "APP_BLOCKED" else "INVALID_PARAMS")
                .put("message", "Refusing to launch invalid, protected, or self package $pkg on virtual display")
                .toString()
        }
        val safeUserId = userId.coerceAtLeast(0)
        val displayId = currentDisplayId
        if (displayId <= 0) {
            return JSONObject()
                .put("ok", false)
                .put("code", "DISPLAY_NOT_ACTIVE")
                .put("message", "Virtual display is not active")
                .toString()
        }

        // Main-screen collision guard: never steal an app the user is actively using on display 0.
        val (mainPkg, _) = queryTopAppOnDisplay(0)
        if (mainPkg != null && mainPkg == pkg) {
            return JSONObject()
                .put("ok", false)
                .put("code", "APP_IN_USE_ON_MAIN")
                .put("message", "App $pkg is currently open on the user's main screen")
                .toString()
        }

        if (muteAudio) {
            mutePackageAudio(pkg, safeUserId)
        }

        ensureVirtualDisplayInteractive(displayId, USER_ACTIVITY_EVENT_OTHER)
        val launched = launchViaShellOrOptions(pkg, displayId, safeUserId)
        if (!launched) {
            return JSONObject()
                .put("ok", false)
                .put("code", "INTERNAL_ERROR")
                .put("message", "Failed to launch $pkg (user $safeUserId) on virtual display $displayId")
                .toString()
        }

        val newEpoch = epoch.incrementAndGet()
        SystemClock.sleep(300)
        val (fgPkg, fgAct) = queryTopAppOnDisplay(displayId)
        return JSONObject()
            .put("ok", true)
            .put("display_id", displayId)
            .put("epoch", newEpoch)
            .put("foreground_package", fgPkg ?: pkg)
            .put("foreground_activity", fgAct ?: JSONObject.NULL)
            .put("width", displayWidth)
            .put("height", displayHeight)
            .toString()
    }

    private fun resolveLaunchComponent(pkg: String, userId: Int): String? {
        if (!isValidPackageName(pkg)) return null
        if (userId <= 0) {
            context.packageManager.getLaunchIntentForPackage(pkg)?.component?.flattenToShortString()?.let {
                if (isValidComponentName(it)) return it
            }
        }
        val cmd = mutableListOf("pm", "resolve-activity", "--brief")
        if (userId > 0) {
            cmd += "--user"
            cmd += userId.toString()
        }
        cmd += listOf("-a", "android.intent.action.MAIN", "-c", "android.intent.category.LAUNCHER", pkg)
        val resolved = execCommand(cmd)
        if (!resolved.isNullOrBlank()) {
            for (line in resolved.lineSequence().map { it.trim() }) {
                if (line.contains("/") && !line.startsWith("priority=") && !line.contains(" ") && isValidComponentName(line)) {
                    return line
                }
            }
        }
        return context.packageManager.getLaunchIntentForPackage(pkg)?.component?.flattenToShortString()
            ?.takeIf { isValidComponentName(it) }
    }

    private fun launchViaShellOrOptions(pkg: String, displayId: Int, userId: Int): Boolean {
        if (!isValidPackageName(pkg)) return false
        val component = resolveLaunchComponent(pkg, userId)
        if (component != null && isValidComponentName(component)) {
            val cmd = mutableListOf("am", "start")
            if (userId > 0) {
                cmd += "--user"
                cmd += userId.toString()
            }
            cmd += listOf("--display", displayId.toString(), "-n", component)
            val out = execCommand(cmd)
            if (out != null && !out.contains("Error:", ignoreCase = true) && !out.contains("Exception", ignoreCase = true)) {
                return true
            }
        }
        // Fallback via launcher intent without explicit component
        val genericCmd = mutableListOf("am", "start")
        if (userId > 0) {
            genericCmd += "--user"
            genericCmd += userId.toString()
        }
        genericCmd += listOf(
            "--display",
            displayId.toString(),
            "-a",
            "android.intent.action.MAIN",
            "-c",
            "android.intent.category.LAUNCHER",
            pkg,
        )
        val generic = execCommand(genericCmd)
        if (generic != null && !generic.contains("Error:", ignoreCase = true) && !generic.contains("Exception", ignoreCase = true)) {
            return true
        }
        // Final fallback via ActivityOptions for user 0
        if (userId <= 0) {
            val launchIntent = context.packageManager.getLaunchIntentForPackage(pkg)
            if (launchIntent != null) {
                try {
                    val options = ActivityOptions.makeBasic().setLaunchDisplayId(displayId)
                    launchIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    context.startActivity(launchIntent, options.toBundle())
                    return true
                } catch (_: Throwable) {
                }
            }
        }
        return false
    }

    override fun injectTap(expectedEpoch: Long, x: Float, y: Float, durationMs: Int): Boolean {
        enforceCallerUid()
        val displayId = requireValidVirtualDisplay(expectedEpoch) ?: return false
        if (!ensureVirtualDisplayInteractive(displayId, USER_ACTIVITY_EVENT_TOUCH)) return false
        val downTime = SystemClock.uptimeMillis()
        val holdMs = durationMs.coerceIn(30, 3_000).toLong()
        touchActive = true
        lastDownTime = downTime
        lastTouchX = x
        lastTouchY = y
        val downOk = injectMotionInternal(displayId, downTime, downTime, MotionEvent.ACTION_DOWN, x, y, 0)
        if (!downOk) {
            touchActive = false
            return false
        }
        SystemClock.sleep(holdMs)
        if (epoch.get() != expectedEpoch) {
            // Fence tripped mid-gesture; cancel instead of lifting.
            return false
        }
        val upTime = SystemClock.uptimeMillis()
        val upOk = injectMotionInternal(displayId, downTime, upTime, MotionEvent.ACTION_UP, x, y, 0)
        touchActive = false
        return upOk
    }

    override fun injectSwipe(
        expectedEpoch: Long,
        x1: Float,
        y1: Float,
        x2: Float,
        y2: Float,
        durationMs: Int,
    ): Boolean {
        enforceCallerUid()
        val displayId = requireValidVirtualDisplay(expectedEpoch) ?: return false
        if (!ensureVirtualDisplayInteractive(displayId, USER_ACTIVITY_EVENT_TOUCH)) return false
        val totalMs = durationMs.coerceIn(80, 3_000)
        val steps = max(4, totalMs / 16)
        val downTime = SystemClock.uptimeMillis()
        touchActive = true
        lastDownTime = downTime
        lastTouchX = x1
        lastTouchY = y1

        if (!injectMotionInternal(displayId, downTime, downTime, MotionEvent.ACTION_DOWN, x1, y1, 0)) {
            touchActive = false
            return false
        }
        for (i in 1..steps) {
            if (epoch.get() != expectedEpoch) {
                return false
            }
            val t = i.toFloat() / steps.toFloat()
            val cx = x1 + (x2 - x1) * t
            val cy = y1 + (y2 - y1) * t
            lastTouchX = cx
            lastTouchY = cy
            val targetTime = downTime + (totalMs * t).roundToInt()
            val sleepMs = targetTime - SystemClock.uptimeMillis()
            if (sleepMs > 0) SystemClock.sleep(sleepMs)
            if (!injectMotionInternal(displayId, downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_MOVE, cx, cy, 0)) {
                touchActive = false
                return false
            }
        }
        if (epoch.get() != expectedEpoch) return false
        val upOk = injectMotionInternal(displayId, downTime, SystemClock.uptimeMillis(), MotionEvent.ACTION_UP, x2, y2, 0)
        touchActive = false
        return upOk
    }

    override fun injectTouchEvent(
        expectedEpoch: Long,
        action: Int,
        x: Float,
        y: Float,
        downTime: Long,
        eventTime: Long,
    ): Boolean {
        enforceCallerUid()
        // Direct human takeover touch uses expectedEpoch == 0; AI touch must match epoch.
        val displayId = currentDisplayId
        if (displayId <= 0) return false
        if (expectedEpoch > 0 && epoch.get() != expectedEpoch) return false
        if (action == MotionEvent.ACTION_DOWN) {
            if (!ensureVirtualDisplayInteractive(displayId, USER_ACTIVITY_EVENT_TOUCH)) return false
        } else if (action != MotionEvent.ACTION_CANCEL) {
            getPowerService()?.let { bumpDisplayUserActivity(it, displayId, USER_ACTIVITY_EVENT_TOUCH, force = false) }
        }
        val now = SystemClock.uptimeMillis()
        val dt = if (downTime > 0) downTime else now
        val et = if (eventTime > 0) eventTime else now
        return injectMotionInternal(displayId, dt, et, action, x, y, 0)
    }

    override fun injectKey(expectedEpoch: Long, keyCode: Int): Boolean {
        enforceCallerUid()
        val displayId = requireValidVirtualDisplay(expectedEpoch) ?: return false
        if (!ensureVirtualDisplayInteractive(displayId, USER_ACTIVITY_EVENT_BUTTON)) return false
        val now = SystemClock.uptimeMillis()
        val flags = KeyEvent.FLAG_FROM_SYSTEM or KeyEvent.FLAG_VIRTUAL_HARD_KEY
        val down = KeyEvent(now, now, KeyEvent.ACTION_DOWN, keyCode, 0, 0, KeyCharacterMap.VIRTUAL_KEYBOARD, 0, flags, InputDevice.SOURCE_KEYBOARD)
        val up = KeyEvent(now, now + 25, KeyEvent.ACTION_UP, keyCode, 0, 0, KeyCharacterMap.VIRTUAL_KEYBOARD, 0, flags, InputDevice.SOURCE_KEYBOARD)
        setEventDisplayId(down, displayId)
        setEventDisplayId(up, displayId)
        val ok1 = injectInputEventInternal(down)
        SystemClock.sleep(25)
        val ok2 = injectInputEventInternal(up)
        return ok1 && ok2
    }

    override fun injectTextViaClipboard(expectedEpoch: Long, text: String): Boolean {
        enforceCallerUid()
        val displayId = requireValidVirtualDisplay(expectedEpoch) ?: return false
        if (text.isEmpty()) return true

        val clipService = getClipboardService()
        val prevClip = try {
            clipService?.let { getPrimaryClip(it) }
        } catch (_: Throwable) {
            null
        }
        val clip = ClipData.newPlainText("vibex", text).apply {
            val extras = PersistableBundle().apply {
                putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
                putBoolean("android.content.extra.IS_SENSITIVE", true)
                putBoolean("com.android.systemui.SUPPRESS_CLIPBOARD_OVERLAY", true)
            }
            description.extras = extras
        }
        if (clipService == null || !setPrimaryClip(clipService, clip)) {
            return false
        }
        SystemClock.sleep(40)
        // Paste into focused field on the virtual display via KEYCODE_PASTE.
        val pasted = injectKey(expectedEpoch, KeyEvent.KEYCODE_PASTE)
        SystemClock.sleep(100)
        // Conditionally restore user's original clipboard if nothing else overwrote it.
        if (prevClip != null) {
            try {
                val current = getPrimaryClip(clipService)
                val currentText = current?.getItemAt(0)?.text?.toString()
                if (currentText == text) {
                    setPrimaryClip(clipService, prevClip)
                }
            } catch (_: Throwable) {
            }
        }
        return pasted
    }

    override fun getEpoch(): Long {
        enforceCallerUid()
        return epoch.get()
    }

    override fun fenceAndCancel(reason: String?): Long {
        enforceCallerUid()
        val next = epoch.incrementAndGet()
        val displayId = currentDisplayId
        if (displayId > 0 && touchActive) {
            val now = SystemClock.uptimeMillis()
            // Always send ACTION_CANCEL with FLAG_CANCELED, NEVER ACTION_UP, so a mid-drag
            // or mid-tap never commits an accidental click on takeover / emergency stop.
            injectMotionInternal(
                displayId,
                if (lastDownTime > 0) lastDownTime else now,
                now,
                MotionEvent.ACTION_CANCEL,
                lastTouchX,
                lastTouchY,
                MOTION_FLAG_CANCELED,
            )
            touchActive = false
        }
        Log.i(TAG, "InputFence advanced to epoch=$next reason=$reason")
        return next
    }

    override fun restoreAllMutedAudioJson(): String {
        enforceCallerUid()
        val restored = restoreAllMutedAudioInternal()
        return JSONObject()
            .put("restored_audio_packages", JSONArray(restored))
            .toString()
    }

    override fun getMainTopAppJson(): String {
        enforceCallerUid()
        val (pkg, act) = queryTopAppOnDisplay(0)
        return JSONObject()
            .put("ok", true)
            .put("foreground_package", pkg ?: JSONObject.NULL)
            .put("foreground_activity", act ?: JSONObject.NULL)
            .toString()
    }

    override fun listUserProfilesJson(): String {
        enforceCallerUid()
        val out = execCommand(listOf("pm", "list", "users")) ?: ""
        val regex = Regex("""UserInfo\{(\d+):([^:}]*):([^}]*)\}""")
        val profiles = JSONArray()
        for (line in out.lineSequence()) {
            val match = regex.find(line) ?: continue
            val uid = match.groupValues[1].toIntOrNull() ?: continue
            val rawName = match.groupValues[2].trim()
            val flags = match.groupValues[3].trim()
            val label = when {
                uid == 0 -> "Personal"
                rawName.contains("work", ignoreCase = true) ||
                    rawName.contains("工作") ||
                    flags.contains("20") -> rawName.ifEmpty { "Work" }
                uid == 999 || rawName.contains("multi", ignoreCase = true) ||
                    rawName.contains("clone", ignoreCase = true) ||
                    rawName.contains("分身") -> rawName.ifEmpty { "Dual App" }
                else -> rawName.ifEmpty { "User $uid" }
            }
            val packages = JSONArray()
            if (uid != 0) {
                val pkgDump = execCommand(listOf("pm", "list", "packages", "-3", "--user", uid.toString())) ?: ""
                for (pLine in pkgDump.lineSequence()) {
                    val trimmed = pLine.trim()
                    if (trimmed.startsWith("package:")) {
                        val pkg = trimmed.removePrefix("package:").trim()
                        if (isValidPackageName(pkg) && pkg != VIBEX_PACKAGE) {
                            packages.put(pkg)
                        }
                    }
                }
            }
            profiles.put(
                JSONObject()
                    .put("user_id", uid)
                    .put("name", rawName)
                    .put("profile_label", label)
                    .put("packages", packages),
            )
        }
        return JSONObject()
            .put("ok", true)
            .put("profiles", profiles)
            .toString()
    }

    override fun moveTopTaskToMainJson(): String {
        enforceCallerUid()
        val displayId = currentDisplayId
        val nextEpoch = fenceAndCancel("handoff_to_user")
        if (displayId <= 0) {
            return JSONObject()
                .put("ok", false)
                .put("code", "DISPLAY_NOT_ACTIVE")
                .put("message", "Virtual display is not active")
                .put("epoch", nextEpoch)
                .toString()
        }

        val topTask = queryTopTaskOnDisplay(displayId)
        val (fgPkg, _) = queryTopAppOnDisplay(displayId)
        val targetPkg = topTask?.second ?: fgPkg
        val taskId = topTask?.first ?: -1

        // Restore audio for the handed-off package so the user can interact normally on main screen.
        if (!targetPkg.isNullOrBlank()) {
            unmutePackageAudioAllUsers(targetPkg)
        }

        var moved = false
        if (taskId > 0) {
            moved = moveRootTaskToDisplayInternal(taskId, 0)
            if (!moved) {
                val out = execCommand(listOf("am", "display", "move-stack", taskId.toString(), "0"))
                moved = out != null && !out.contains("Error", ignoreCase = true) && !out.contains("Exception", ignoreCase = true)
            }
        }
        if (!moved && !targetPkg.isNullOrBlank() && isValidPackageName(targetPkg)) {
            moved = launchViaShellOrOptions(targetPkg, 0, 0)
        }

        return JSONObject()
            .put("ok", moved)
            .put("moved_to_main", moved)
            .put("task_id", taskId)
            .put("package_name", targetPkg ?: JSONObject.NULL)
            .put("epoch", nextEpoch)
            .apply {
                if (!moved) {
                    put("code", "HANDOFF_FAILED")
                    put("message", "Unable to move virtual display task to main screen")
                }
            }
            .toString()
    }

    override fun movePackageToVirtualDisplayJson(
        packageName: String,
        userId: Int,
        muteAudio: Boolean,
    ): String {
        enforceCallerUid()
        val pkg = packageName.trim()
        if (!isValidPackageName(pkg) || pkg == VIBEX_PACKAGE) {
            return JSONObject()
                .put("ok", false)
                .put("code", if (pkg == VIBEX_PACKAGE) "APP_BLOCKED" else "INVALID_PARAMS")
                .put("message", "Refusing to move invalid, protected, or self package $pkg to virtual display")
                .toString()
        }
        val safeUserId = userId.coerceAtLeast(0)
        val displayId = currentDisplayId
        if (displayId <= 0) {
            return JSONObject()
                .put("ok", false)
                .put("code", "DISPLAY_NOT_ACTIVE")
                .put("message", "Virtual display is not active")
                .toString()
        }

        if (muteAudio) {
            mutePackageAudio(pkg, safeUserId)
        }

        ensureVirtualDisplayInteractive(displayId, USER_ACTIVITY_EVENT_OTHER)
        var movedExistingTask = false
        var fellBackToLaunch = false
        val mainTaskId = queryTaskIdForPackageOnDisplay(0, pkg)
        if (mainTaskId > 0) {
            movedExistingTask = moveRootTaskToDisplayInternal(mainTaskId, displayId)
            if (!movedExistingTask) {
                val out = execCommand(listOf("am", "display", "move-stack", mainTaskId.toString(), displayId.toString()))
                movedExistingTask = out != null && !out.contains("Error", ignoreCase = true) && !out.contains("Exception", ignoreCase = true)
            }
        }
        var returned = movedExistingTask
        if (!returned) {
            returned = launchViaShellOrOptions(pkg, displayId, safeUserId)
            fellBackToLaunch = returned
        }

        val nextEpoch = epoch.incrementAndGet()
        if (returned) {
            SystemClock.sleep(250)
        }
        val (fgPkg, fgAct) = queryTopAppOnDisplay(displayId)
        return JSONObject()
            .put("ok", returned)
            .put("returned_to_virtual", returned)
            .put("moved_existing_task", movedExistingTask)
            .put("fell_back_to_launch", fellBackToLaunch)
            .put("display_id", displayId)
            .put("package_name", fgPkg ?: pkg)
            .put("foreground_activity", fgAct ?: JSONObject.NULL)
            .put("epoch", nextEpoch)
            .apply {
                if (!returned) {
                    put("code", "HANDOFF_FAILED")
                    put("message", "Unable to move $pkg to virtual display $displayId")
                }
            }
            .toString()
    }

    override fun captureMainDisplayToFd(outFd: ParcelFileDescriptor?): Boolean {
        enforceCallerUid()
        if (outFd == null) return false
        return try {
            var wrote = 0L
            ParcelFileDescriptor.AutoCloseOutputStream(outFd).use { os ->
                val proc = ProcessBuilder("screencap", "-p").start()
                try {
                    proc.inputStream.use { input ->
                        wrote = input.copyTo(os)
                    }
                    os.flush()
                    val exit = proc.waitFor()
                    exit == 0 && wrote > 64L
                } finally {
                    proc.destroy()
                }
            }
        } catch (t: Throwable) {
            Log.w(TAG, "captureMainDisplayToFd failed: ${t.message}")
            false
        }
    }

    private fun moveRootTaskToDisplayInternal(taskId: Int, targetDisplayId: Int): Boolean {
        if (taskId <= 0 || targetDisplayId < 0) return false
        return try {
            val atmClass = Class.forName("android.app.ActivityTaskManager")
            val service = atmClass.getMethod("getService").invoke(null) ?: return false
            val method = service.javaClass.getMethod(
                "moveRootTaskToDisplay",
                Int::class.javaPrimitiveType,
                Int::class.javaPrimitiveType,
            )
            method.invoke(service, taskId, targetDisplayId)
            true
        } catch (t: Throwable) {
            Log.d(TAG, "moveRootTaskToDisplay($taskId -> $targetDisplayId) failed: ${t.message}")
            false
        }
    }

    private fun requireValidVirtualDisplay(expectedEpoch: Long): Int? {
        val displayId = currentDisplayId
        if (displayId <= 0) return null
        if (expectedEpoch > 0 && epoch.get() != expectedEpoch) return null
        return displayId
    }

    private fun injectMotionInternal(
        displayId: Int,
        downTime: Long,
        eventTime: Long,
        action: Int,
        x: Float,
        y: Float,
        flags: Int,
    ): Boolean {
        if (displayId <= 0) return false
        val props = arrayOf(MotionEvent.PointerProperties().apply {
            id = 0
            toolType = MotionEvent.TOOL_TYPE_FINGER
        })
        val coords = arrayOf(MotionEvent.PointerCoords().apply {
            this.x = x
            this.y = y
            pressure = if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) 0f else 1f
            size = 1f
        })
        val ev = MotionEvent.obtain(
            downTime,
            eventTime,
            action,
            1,
            props,
            coords,
            0,
            0,
            1.0f,
            1.0f,
            0,
            0,
            InputDevice.SOURCE_TOUCHSCREEN,
            flags,
        )
        return try {
            setEventDisplayId(ev, displayId)
            injectInputEventInternal(ev)
        } finally {
            ev.recycle()
        }
    }

    private fun setEventDisplayId(event: InputEvent, displayId: Int) {
        try {
            val method = InputEvent::class.java.getMethod("setDisplayId", Int::class.javaPrimitiveType)
            method.invoke(event, displayId)
        } catch (t: Throwable) {
            Log.w(TAG, "setDisplayId reflection failed", t)
        }
    }

    private fun injectInputEventInternal(event: InputEvent): Boolean {
        return try {
            val imGlobal = try {
                Class.forName("android.hardware.input.InputManagerGlobal")
            } catch (_: ClassNotFoundException) {
                Class.forName("android.hardware.input.InputManager")
            }
            val instance = imGlobal.getMethod("getInstance").invoke(null) ?: return false
            val method = instance.javaClass.getMethod(
                "injectInputEvent",
                InputEvent::class.java,
                Int::class.javaPrimitiveType,
            )
            (method.invoke(instance, event, INJECT_MODE_WAIT_FOR_RESULT) as? Boolean) ?: false
        } catch (t: Throwable) {
            Log.w(TAG, "injectInputEvent failed", t)
            false
        }
    }

    /**
     * Ensures the virtual display's isolated PowerGroup (`FLAG_OWN_DISPLAY_GROUP`) is awake and
     * interactive without ever waking physical display 0.
     *
     * When the phone is locked or screen-off, Android puts the virtual display's PowerGroup into
     * DOZING (`displayInteractive=false`), causing `InputDispatcher` to silently drop injected
     * events even though `injectInputEvent` still returns `true`.
     */
    private fun ensureVirtualDisplayInteractive(displayId: Int, userActivityEvent: Int): Boolean {
        if (displayId <= 0) return false
        val power = getPowerService() ?: return true
        val initial = queryDisplayInteractive(power, displayId)
        if (initial == true) {
            bumpDisplayUserActivity(power, displayId, userActivityEvent, force = false)
            return true
        }

        val wokeByDisplayApi = wakeDisplayGroupOnly(power, displayId)
        val wokeRequested = if (wokeByDisplayApi) true else acquireDisplayWakeLock(power, displayId)

        if (initial == null) {
            bumpDisplayUserActivity(power, displayId, userActivityEvent, force = true)
            return true
        }

        if (wokeRequested && waitForDisplayInteractive(power, displayId)) {
            bumpDisplayUserActivity(power, displayId, userActivityEvent, force = true)
            Log.i(TAG, "Woke isolated PowerGroup for virtual displayId=$displayId (display 0 untouched)")
            return true
        }

        // Fallback if wakeUpWithDisplayId returned without flipping interactive state.
        if (wokeByDisplayApi && acquireDisplayWakeLock(power, displayId) && waitForDisplayInteractive(power, displayId)) {
            bumpDisplayUserActivity(power, displayId, userActivityEvent, force = true)
            Log.i(TAG, "Woke virtual displayId=$displayId via display-scoped wake lock")
            return true
        }

        Log.w(TAG, "Virtual displayId=$displayId stayed non-interactive; refusing silent input drop")
        return false
    }

    private fun waitForDisplayInteractive(power: Any, displayId: Int): Boolean {
        val deadline = SystemClock.uptimeMillis() + INTERACTIVE_WAIT_TIMEOUT_MS
        while (SystemClock.uptimeMillis() < deadline) {
            if (queryDisplayInteractive(power, displayId) == true) {
                // Allow InputDispatcher to observe the displayInteractive flip before ACTION_DOWN.
                SystemClock.sleep(INTERACTIVE_SETTLE_MS)
                return true
            }
            SystemClock.sleep(INTERACTIVE_POLL_INTERVAL_MS)
        }
        if (queryDisplayInteractive(power, displayId) == true) {
            SystemClock.sleep(INTERACTIVE_SETTLE_MS)
            return true
        }
        return false
    }

    private fun getPowerService(): Any? {
        cachedPowerService?.let { return it }
        return try {
            val sm = Class.forName("android.os.ServiceManager")
            val binder = sm.getMethod("getService", String::class.java).invoke(null, "power") as? IBinder
                ?: return null
            val stub = Class.forName("android.os.IPowerManager\$Stub")
            val service = stub.getMethod("asInterface", IBinder::class.java).invoke(null, binder)
                ?: return null
            cachedPowerService = service
            service
        } catch (t: Throwable) {
            Log.w(TAG, "IPowerManager lookup failed: ${t.message}")
            null
        }
    }

    private fun queryDisplayInteractive(power: Any, displayId: Int): Boolean? {
        if (displayId <= 0) return false
        return try {
            val method = power.javaClass.getMethod("isDisplayInteractive", Int::class.javaPrimitiveType)
            method.invoke(power, displayId) as? Boolean
        } catch (t: Throwable) {
            val cause = (t as? java.lang.reflect.InvocationTargetException)?.targetException ?: t
            Log.d(TAG, "IPowerManager.isDisplayInteractive unavailable: ${cause.javaClass.simpleName}: ${cause.message}")
            null
        }
    }

    private fun wakeDisplayGroupOnly(power: Any, displayId: Int): Boolean {
        if (displayId <= 0) return false
        return try {
            val method = power.javaClass.getMethod(
                "wakeUpWithDisplayId",
                Long::class.javaPrimitiveType,
                Int::class.javaPrimitiveType,
                String::class.java,
                String::class.java,
                Int::class.javaPrimitiveType,
            )
            method.invoke(
                power,
                SystemClock.uptimeMillis(),
                WAKE_REASON_APPLICATION,
                "vibex:vscreen",
                "com.android.shell",
                displayId,
            )
            true
        } catch (t: Throwable) {
            val cause = (t as? java.lang.reflect.InvocationTargetException)?.targetException ?: t
            Log.w(TAG, "IPowerManager.wakeUpWithDisplayId($displayId) failed: ${cause.javaClass.simpleName}: ${cause.message}")
            false
        }
    }

    private fun bumpDisplayUserActivity(power: Any, displayId: Int, event: Int, force: Boolean) {
        if (displayId <= 0) return
        val now = SystemClock.uptimeMillis()
        if (!force && (now - lastUserActivityMs) < USER_ACTIVITY_THROTTLE_MS) return
        try {
            val method = power.javaClass.getMethod(
                "userActivity",
                Int::class.javaPrimitiveType,
                Long::class.javaPrimitiveType,
                Int::class.javaPrimitiveType,
                Int::class.javaPrimitiveType,
            )
            method.invoke(power, displayId, now, event, 0)
            lastUserActivityMs = now
        } catch (t: Throwable) {
            val cause = (t as? java.lang.reflect.InvocationTargetException)?.targetException ?: t
            Log.d(TAG, "IPowerManager.userActivity($displayId) unavailable: ${cause.javaClass.simpleName}: ${cause.message}")
        }
    }

    private fun acquireDisplayWakeLock(power: Any, displayId: Int): Boolean {
        if (displayId <= 0) return false
        synchronized(powerWakeLockGuard) {
            releaseDisplayWakeLockLocked(power)
            val token: IBinder = Binder()
            val flags = SCREEN_DIM_WAKE_LOCK or ACQUIRE_CAUSES_WAKEUP
            for (method in power.javaClass.methods) {
                if (method.name != "acquireWakeLock") continue
                val params = method.parameterTypes
                if (params.size !in 7..8 || params[6] != Int::class.javaPrimitiveType) continue
                val args: Array<Any?> = if (params.size == 8) {
                    arrayOf(token, flags, "vibex:vscreen", "com.android.shell", null, null, displayId, null)
                } else {
                    arrayOf(token, flags, "vibex:vscreen", "com.android.shell", null, null, displayId)
                }
                try {
                    method.invoke(power, *args)
                    displayWakeLockToken = token
                    displayWakeLockDisplayId = displayId
                    return true
                } catch (t: Throwable) {
                    val cause = (t as? java.lang.reflect.InvocationTargetException)?.targetException ?: t
                    Log.w(TAG, "IPowerManager.acquireWakeLock(displayId=$displayId) failed: ${cause.javaClass.simpleName}: ${cause.message}")
                }
            }
            return false
        }
    }

    private fun releaseDisplayWakeLock() {
        val power = cachedPowerService ?: return
        synchronized(powerWakeLockGuard) {
            releaseDisplayWakeLockLocked(power)
        }
    }

    private fun releaseDisplayWakeLockLocked(power: Any) {
        val token = displayWakeLockToken ?: return
        displayWakeLockToken = null
        displayWakeLockDisplayId = -1
        try {
            val method = power.javaClass.getMethod(
                "releaseWakeLock",
                IBinder::class.java,
                Int::class.javaPrimitiveType,
            )
            method.invoke(power, token, 0)
        } catch (t: Throwable) {
            val cause = (t as? java.lang.reflect.InvocationTargetException)?.targetException ?: t
            Log.d(TAG, "IPowerManager.releaseWakeLock failed: ${cause.javaClass.simpleName}: ${cause.message}")
        }
    }

    private fun getClipboardService(): Any? {
        return try {
            val sm = Class.forName("android.os.ServiceManager")
            val binder = sm.getMethod("getService", String::class.java).invoke(null, "clipboard") as? IBinder
                ?: return null
            val stub = Class.forName("android.content.IClipboard\$Stub")
            stub.getMethod("asInterface", IBinder::class.java).invoke(null, binder)
        } catch (t: Throwable) {
            Log.w(TAG, "IClipboard lookup failed", t)
            null
        }
    }

    private fun getPrimaryClip(service: Any): ClipData? {
        for (method in service.javaClass.methods) {
            if (method.name != "getPrimaryClip") continue
            val params = method.parameterTypes
            val args = when (params.size) {
                2 -> arrayOf<Any?>("com.android.shell", 0)
                3 -> arrayOf<Any?>("com.android.shell", null, 0)
                4 -> arrayOf<Any?>("com.android.shell", null, 0, 0)
                else -> continue
            }
            return try {
                method.invoke(service, *args) as? ClipData
            } catch (_: Throwable) {
                null
            }
        }
        return null
    }

    private fun setPrimaryClip(service: Any, clip: ClipData): Boolean {
        for (method in service.javaClass.methods) {
            if (method.name != "setPrimaryClip") continue
            val params = method.parameterTypes
            val args = when (params.size) {
                3 -> arrayOf<Any?>(clip, "com.android.shell", 0)
                4 -> arrayOf<Any?>(clip, "com.android.shell", null, 0)
                5 -> arrayOf<Any?>(clip, "com.android.shell", null, 0, 0)
                else -> continue
            }
            try {
                method.invoke(service, *args)
                return true
            } catch (_: Throwable) {
            }
        }
        return false
    }

    private fun audioLedgerKey(pkg: String, userId: Int): String =
        if (userId > 0) "$userId:$pkg" else pkg

    private fun parseAudioLedgerKey(entry: String): Pair<Int, String> {
        val idx = entry.indexOf(':')
        if (idx > 0) {
            val uid = entry.substring(0, idx).toIntOrNull()
            if (uid != null) {
                return uid to entry.substring(idx + 1)
            }
        }
        return 0 to entry
    }

    private fun setPlayAudioAppOp(pkg: String, userId: Int, mode: String) {
        if (!isValidPackageName(pkg)) return
        val cmd = mutableListOf("appops", "set")
        if (userId > 0) {
            cmd += "--user"
            cmd += userId.toString()
        }
        cmd += listOf(pkg, "PLAY_AUDIO", mode)
        execCommand(cmd)
    }

    private fun mutePackageAudio(pkg: String, userId: Int = 0) {
        if (!isValidPackageName(pkg)) return
        val safeUid = userId.coerceAtLeast(0)
        val key = audioLedgerKey(pkg, safeUid)
        if (mutedPackages.add(key)) {
            saveAudioLedger()
        }
        setPlayAudioAppOp(pkg, safeUid, "ignore")
    }

    private fun unmutePackageAudioAllUsers(pkg: String) {
        val matches = mutedPackages.filter { parseAudioLedgerKey(it).second == pkg }
        for (entry in matches) {
            val (uid, p) = parseAudioLedgerKey(entry)
            setPlayAudioAppOp(p, uid, "allow")
            mutedPackages.remove(entry)
        }
        if (matches.isNotEmpty()) {
            saveAudioLedger()
        }
    }

    private fun restoreAllMutedAudioInternal(): List<String> {
        val snapshot = mutedPackages.toList()
        val restoredPkgs = mutableListOf<String>()
        for (entry in snapshot) {
            val (uid, pkg) = parseAudioLedgerKey(entry)
            setPlayAudioAppOp(pkg, uid, "allow")
            mutedPackages.remove(entry)
            if (isValidPackageName(pkg)) {
                restoredPkgs.add(pkg)
            }
        }
        saveAudioLedger()
        return restoredPkgs
    }

    private fun loadAudioLedger() {
        try {
            val f = File(LEDGER_PATH)
            if (f.exists()) {
                f.readLines().map { it.trim() }.filter { it.isNotEmpty() }.forEach { entry ->
                    val (_, pkg) = parseAudioLedgerKey(entry)
                    if (isValidPackageName(pkg)) {
                        mutedPackages.add(entry)
                    }
                }
            }
        } catch (_: Throwable) {
        }
    }

    private fun saveAudioLedger() {
        try {
            val f = File(LEDGER_PATH)
            if (mutedPackages.isEmpty()) {
                if (f.exists()) f.delete()
            } else {
                f.writeText(mutedPackages.joinToString("\n"))
            }
        } catch (_: Throwable) {
        }
    }

    private fun queryTopAppOnDisplay(displayId: Int): Pair<String?, String?> {
        if (displayId < 0) return null to null
        val dump = execCommand(listOf("dumpsys", "activity", "activities"))
            ?: return null to null
        var inDisplay = false
        val regex = Regex("""([a-zA-Z0-9_.]+)/([a-zA-Z0-9_.$]+)""")
        for (line in dump.lineSequence()) {
            val trimmed = line.trim()
            if (trimmed.startsWith("Display #")) {
                inDisplay = trimmed.startsWith("Display #$displayId ") || trimmed == "Display #$displayId"
                continue
            }
            if (!inDisplay) continue
            if (!trimmed.contains("topResumedActivity") && !trimmed.contains("mResumedActivity")) continue
            val match = regex.find(trimmed) ?: continue
            val pkg = match.groupValues[1]
            val act = "${match.groupValues[1]}/${match.groupValues[2]}"
            return pkg to act
        }
        return null to null
    }

    private fun queryTopTaskOnDisplay(displayId: Int): Pair<Int, String>? {
        if (displayId < 0) return null
        val dump = execCommand(listOf("dumpsys", "activity", "activities"))
            ?: return null
        val taskRegex = Regex("""Task\{[0-9a-fA-F]+\s+#(\d+)\s+type=standard\s+A=\d+:([a-zA-Z0-9_.]+)""")
        val fallbackRegex = Regex("""Task\{[0-9a-fA-F]+\s+#(\d+).*?(?:A=\d+:|affinity=)([a-zA-Z0-9_.]+)""")
        var inDisplay = false
        for (line in dump.lineSequence()) {
            val trimmed = line.trim()
            if (trimmed.startsWith("Display #")) {
                inDisplay = trimmed.startsWith("Display #$displayId ") || trimmed == "Display #$displayId"
                continue
            }
            if (!inDisplay) continue
            if (!trimmed.contains("* Task{")) continue
            val match = taskRegex.find(trimmed) ?: fallbackRegex.find(trimmed) ?: continue
            val tid = match.groupValues[1].toIntOrNull() ?: continue
            val pkg = match.groupValues[2]
            if (pkg.isNotEmpty() && pkg != VIBEX_PACKAGE) {
                return tid to pkg
            }
        }
        return null
    }

    private fun queryTaskIdForPackageOnDisplay(displayId: Int, targetPkg: String): Int {
        if (displayId < 0 || targetPkg.isBlank()) return -1
        val dump = execCommand(listOf("dumpsys", "activity", "activities"))
            ?: return -1
        val taskRegex = Regex("""Task\{[0-9a-fA-F]+\s+#(\d+).*""")
        var inDisplay = false
        for (line in dump.lineSequence()) {
            val trimmed = line.trim()
            if (trimmed.startsWith("Display #")) {
                inDisplay = trimmed.startsWith("Display #$displayId ") || trimmed == "Display #$displayId"
                continue
            }
            if (!inDisplay) continue
            if (!trimmed.contains("* Task{")) continue
            if (!trimmed.contains(targetPkg)) continue
            val match = taskRegex.find(trimmed) ?: continue
            val tid = match.groupValues[1].toIntOrNull()
            if (tid != null && tid > 0) return tid
        }
        return -1
    }

    private fun execCommand(args: List<String>): String? {
        if (args.isEmpty()) return null
        return try {
            val proc = ProcessBuilder(args).redirectErrorStream(true).start()
            val out = BufferedReader(InputStreamReader(proc.inputStream)).use { it.readText() }
            proc.waitFor()
            out
        } catch (_: Throwable) {
            null
        }
    }
}
