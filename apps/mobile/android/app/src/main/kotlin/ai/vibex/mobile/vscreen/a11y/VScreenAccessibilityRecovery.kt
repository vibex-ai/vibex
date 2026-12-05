package ai.vibex.mobile.vscreen.a11y

import ai.vibex.mobile.vscreen.adb.AdbKeyStore
import ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher
import android.content.Context
import android.provider.Settings
import android.util.Log
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Detects and self-heals Android's `mCrashedServices` ("This service is
 * malfunctioning") state for [VScreenAccessibilityService].
 *
 * When Android or an OEM ROM kills the app process while an accessibility
 * service is bound (LMK while screen is off, Cached Apps Freezer, swipe from
 * Recents, etc.), `AccessibilityServiceConnection.binderDied()` moves the
 * component into `mCrashedServices` while leaving it in
 * `Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES`. AOSP never rebinds a
 * crashed service on its own until it is removed from
 * `ENABLED_ACCESSIBILITY_SERVICES` (which runs
 * `updateCrashedServicesIfNeededLocked()`) and then re-added.
 *
 * Privacy/consent invariant: recovery ONLY runs when the user has ALREADY
 * enabled [VScreenAccessibilityService] in `ENABLED_ACCESSIBILITY_SERVICES`.
 * It never opts a user into accessibility on their behalf.
 */
object VScreenAccessibilityRecovery {
    private const val TAG = "VibexVScreenA11yRec"
    internal const val SERVICE_CLASS_NAME =
        "ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityService"
    private const val AUTO_RECOVERY_COOLDOWN_MS = 15_000L
    private const val CONTENT_OBSERVER_SETTLE_MS = 400L
    private const val REBIND_WAIT_TIMEOUT_MS = 2_000L
    private const val REBIND_POLL_INTERVAL_MS = 100L

    private val recoveryInFlight = AtomicBoolean(false)
    private val lastAttemptAtMs = AtomicLong(0L)

    /**
     * Parses a flattened Android component name (`pkg/cls` or `pkg/.RelCls`)
     * into `(packageName, fullClassName)`. Pure JVM helper for unit tests.
     */
    internal fun normalizeComponentName(entry: String): Pair<String, String>? {
        val trimmed = entry.trim()
        val slash = trimmed.indexOf('/')
        if (slash <= 0 || slash >= trimmed.length - 1) return null
        if (trimmed.indexOf('/', slash + 1) >= 0) return null
        val pkg = trimmed.substring(0, slash).trim()
        val rawCls = trimmed.substring(slash + 1).trim()
        if (pkg.isEmpty() || rawCls.isEmpty()) return null
        val fullCls = if (rawCls.startsWith(".")) "$pkg$rawCls" else rawCls
        return pkg to fullCls
    }

    /**
     * Returns true when `Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES`
     * contains `(packageName, serviceClassName)` in either full or shorthand
     * flattened `ComponentName` syntax.
     */
    internal fun containsServiceComponent(
        enabledServicesSetting: String?,
        packageName: String,
        serviceClassName: String = SERVICE_CLASS_NAME,
    ): Boolean {
        if (enabledServicesSetting.isNullOrBlank()) return false
        return enabledServicesSetting.split(':').any { token ->
            val parsed = normalizeComponentName(token)
            parsed != null && parsed.first == packageName && parsed.second == serviceClassName
        }
    }

    /**
     * Removes every entry matching `(packageName, serviceClassName)` from the
     * colon-separated `ENABLED_ACCESSIBILITY_SERVICES` value while preserving
     * all other enabled accessibility services verbatim.
     */
    internal fun removeServiceComponent(
        enabledServicesSetting: String?,
        packageName: String,
        serviceClassName: String = SERVICE_CLASS_NAME,
    ): String {
        if (enabledServicesSetting.isNullOrBlank()) return ""
        return enabledServicesSetting
            .split(':')
            .map { it.trim() }
            .filter { token ->
                if (token.isEmpty()) return@filter false
                val parsed = normalizeComponentName(token)
                !(parsed != null && parsed.first == packageName && parsed.second == serviceClassName)
            }
            .joinToString(":")
    }

    /**
     * Appends `"$packageName/$serviceClassName"` to a colon-separated
     * `ENABLED_ACCESSIBILITY_SERVICES` value if not already present.
     */
    internal fun appendServiceComponent(
        enabledServicesSetting: String?,
        packageName: String,
        serviceClassName: String = SERVICE_CLASS_NAME,
    ): String {
        val existing = enabledServicesSetting
            ?.split(':')
            ?.map { it.trim() }
            ?.filter { it.isNotEmpty() }
            .orEmpty()
        val alreadyPresent = existing.any { token ->
            val parsed = normalizeComponentName(token)
            parsed != null && parsed.first == packageName && parsed.second == serviceClassName
        }
        if (alreadyPresent) return existing.joinToString(":")
        return (existing + "$packageName/$serviceClassName").joinToString(":")
    }

    /**
     * Returns true when the user has enabled [VScreenAccessibilityService] in
     * Android System Settings (even if the system currently holds it in
     * `mCrashedServices` and refuses to bind it).
     */
    fun isEnabledInSettings(context: Context): Boolean {
        val app = context.applicationContext
        val raw = try {
            Settings.Secure.getString(
                app.contentResolver,
                Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
            )
        } catch (_: Throwable) {
            null
        }
        return containsServiceComponent(raw, app.packageName, SERVICE_CLASS_NAME)
    }

    /**
     * True when the service is listed as enabled in Android Settings yet is not
     * bound to this running process — the signature of AOSP `mCrashedServices`
     * ("This service is malfunctioning") or a cleared `accessibility_enabled`
     * master flag.
     */
    fun isMalfunctioning(context: Context): Boolean =
        !VScreenAccessibilityService.isConnected() && isEnabledInSettings(context)

    /**
     * Attempts to evict [VScreenAccessibilityService] from AOSP's
     * `mCrashedServices` and trigger a fresh system bind by toggling its entry
     * off and back on in `Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES`.
     *
     * Requires `WRITE_SECURE_SETTINGS` (granted automatically by Vibex's
     * privileged daemon / Shizuku service) AND prior user opt-in in Settings.
     *
     * @return true if [VScreenAccessibilityService] is connected after the call.
     */
    suspend fun recoverIfNeeded(
        context: Context,
        force: Boolean = false,
    ): Boolean = withContext(Dispatchers.IO) {
        if (VScreenAccessibilityService.isConnected()) return@withContext true

        val app = context.applicationContext
        if (!isEnabledInSettings(app)) {
            return@withContext false
        }
        if (!AdbKeyStore.hasWriteSecureSettings(app)) {
            return@withContext false
        }

        val now = System.currentTimeMillis()
        if (!force && now - lastAttemptAtMs.get() < AUTO_RECOVERY_COOLDOWN_MS) {
            return@withContext VScreenAccessibilityService.isConnected()
        }
        if (!recoveryInFlight.compareAndSet(false, true)) {
            return@withContext VScreenAccessibilityService.isConnected()
        }

        try {
            lastAttemptAtMs.set(System.currentTimeMillis())
            if (VScreenAccessibilityService.isConnected()) return@withContext true

            val cr = app.contentResolver
            val pkg = app.packageName
            val current = Settings.Secure.getString(
                cr,
                Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
            )
            if (!containsServiceComponent(current, pkg, SERVICE_CLASS_NAME)) {
                return@withContext false
            }

            // Step 1: remove Vibex so AccessibilityManagerService's ContentObserver
            // invokes updateCrashedServicesIfNeededLocked() and clears mCrashedServices.
            val withoutSelf = removeServiceComponent(current, pkg, SERVICE_CLASS_NAME)
            val removed = Settings.Secure.putString(
                cr,
                Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
                withoutSelf,
            )
            if (!removed) {
                Log.w(TAG, "Step 1 failed: unable to update enabled_accessibility_services")
                return@withContext false
            }

            delay(CONTENT_OBSERVER_SETTLE_MS)

            // Step 2: re-read (preserving any concurrent changes to other services),
            // append Vibex back, and assert the master accessibility switch.
            val afterRemove = Settings.Secure.getString(
                cr,
                Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
            )
            val restored = appendServiceComponent(afterRemove, pkg, SERVICE_CLASS_NAME)
            val readded = Settings.Secure.putString(
                cr,
                Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
                restored,
            )
            Settings.Secure.putInt(cr, Settings.Secure.ACCESSIBILITY_ENABLED, 1)
            if (!readded) {
                Log.w(TAG, "Step 2 failed: unable to restore Vibex in enabled_accessibility_services")
                return@withContext false
            }

            // Wait briefly for system_server to bind and invoke onServiceConnected().
            val deadline = System.currentTimeMillis() + REBIND_WAIT_TIMEOUT_MS
            while (System.currentTimeMillis() < deadline) {
                if (VScreenAccessibilityService.isConnected()) {
                    Log.i(TAG, "Automatically recovered malfunctioning VScreenAccessibilityService")
                    PhoneRpcDispatcher.emitReadinessChanged()
                    return@withContext true
                }
                delay(REBIND_POLL_INTERVAL_MS)
            }

            val connected = VScreenAccessibilityService.isConnected()
            if (connected) {
                Log.i(TAG, "Automatically recovered malfunctioning VScreenAccessibilityService")
            } else {
                Log.w(TAG, "Recovery toggle completed, but VScreenAccessibilityService did not bind within ${REBIND_WAIT_TIMEOUT_MS}ms")
            }
            PhoneRpcDispatcher.emitReadinessChanged()
            connected
        } catch (t: Throwable) {
            Log.w(TAG, "Automatic accessibility recovery failed: ${t.message}")
            false
        } finally {
            recoveryInFlight.set(false)
        }
    }
}
