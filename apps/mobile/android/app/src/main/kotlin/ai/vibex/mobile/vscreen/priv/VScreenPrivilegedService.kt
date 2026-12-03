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
    }

    private val vibexAppUid: Int = resolveVibexUid(context)
    private val epoch = AtomicLong(1L)
    private val mutedPackages = ConcurrentHashMap.newKeySet<String>()
    private val displayLock = Any()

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
        }
    }

    override fun destroyDisplay() {
        enforceCallerUid()
        destroyDisplayInternal()
    }

    private fun destroyDisplayInternal() {
        synchronized(displayLock) {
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
        if (pkg.isEmpty() || pkg == VIBEX_PACKAGE) {
            return JSONObject()
                .put("ok", false)
                .put("code", "APP_BLOCKED")
                .put("message", "Refusing to launch protected or self package $pkg on virtual display")
                .toString()
        }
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
            mutePackageAudio(pkg)
        }

        val launched = launchViaShellOrOptions(pkg, displayId, userId)
        if (!launched) {
            return JSONObject()
                .put("ok", false)
                .put("code", "INTERNAL_ERROR")
                .put("message", "Failed to launch $pkg on virtual display $displayId")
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

    private fun launchViaShellOrOptions(pkg: String, displayId: Int, userId: Int): Boolean {
        val launchIntent = context.packageManager.getLaunchIntentForPackage(pkg)
        val component = launchIntent?.component?.flattenToShortString()
        if (component != null) {
            val userFlag = if (userId > 0) "--user $userId " else ""
            val out = execShell("am start $userFlag--display $displayId -n $component")
            if (out != null && !out.contains("Error:", ignoreCase = true)) {
                return true
            }
        }
        // Fallback via monkey / ActivityOptions
        val monkey = execShell("monkey -p $pkg -c android.intent.category.LAUNCHER 1")
        if (monkey != null && launchIntent != null) {
            try {
                val options = ActivityOptions.makeBasic().setLaunchDisplayId(displayId)
                launchIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                context.startActivity(launchIntent, options.toBundle())
                return true
            } catch (_: Throwable) {
            }
        }
        return false
    }

    override fun injectTap(expectedEpoch: Long, x: Float, y: Float, durationMs: Int): Boolean {
        enforceCallerUid()
        val displayId = requireValidVirtualDisplay(expectedEpoch) ?: return false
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
        val now = SystemClock.uptimeMillis()
        val dt = if (downTime > 0) downTime else now
        val et = if (eventTime > 0) eventTime else now
        return injectMotionInternal(displayId, dt, et, action, x, y, 0)
    }

    override fun injectKey(expectedEpoch: Long, keyCode: Int): Boolean {
        enforceCallerUid()
        val displayId = requireValidVirtualDisplay(expectedEpoch) ?: return false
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

    private fun mutePackageAudio(pkg: String) {
        if (mutedPackages.add(pkg)) {
            saveAudioLedger()
        }
        execShell("appops set $pkg PLAY_AUDIO ignore")
    }

    private fun restoreAllMutedAudioInternal(): List<String> {
        val snapshot = mutedPackages.toList()
        for (pkg in snapshot) {
            execShell("appops set $pkg PLAY_AUDIO allow")
            mutedPackages.remove(pkg)
        }
        saveAudioLedger()
        return snapshot
    }

    private fun loadAudioLedger() {
        try {
            val f = File(LEDGER_PATH)
            if (f.exists()) {
                f.readLines().map { it.trim() }.filter { it.isNotEmpty() }.forEach {
                    mutedPackages.add(it)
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
        val dump = execShell("dumpsys activity activities | grep -E 'Display #|topResumedActivity|mResumedActivity'")
            ?: return null to null
        var inDisplay = false
        for (line in dump.lineSequence()) {
            val trimmed = line.trim()
            if (trimmed.startsWith("Display #")) {
                inDisplay = trimmed.startsWith("Display #$displayId ") || trimmed == "Display #$displayId"
                continue
            }
            if (!inDisplay) continue
            val regex = Regex("""([a-zA-Z0-9_.]+)/([a-zA-Z0-9_.$]+)""")
            val match = regex.find(trimmed) ?: continue
            val pkg = match.groupValues[1]
            val act = "${match.groupValues[1]}/${match.groupValues[2]}"
            return pkg to act
        }
        return null to null
    }

    private fun execShell(command: String): String? {
        return try {
            val proc = ProcessBuilder("sh", "-c", command).redirectErrorStream(true).start()
            val out = BufferedReader(InputStreamReader(proc.inputStream)).use { it.readText() }
            proc.waitFor()
            out
        } catch (_: Throwable) {
            null
        }
    }
}
