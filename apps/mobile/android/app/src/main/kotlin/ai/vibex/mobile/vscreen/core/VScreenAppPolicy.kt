package ai.vibex.mobile.vscreen.core

import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject

/**
 * Per-app authorization policy (`ALLOWED` / `READ_ONLY` / `BLOCKED`) enforced on
 * the Android device before launching or injecting actions into the virtual display.
 *
 * Sensitive financial, password-manager, authenticator, and package-installer apps
 * default to `BLOCKED`. The user can inspect and override any package from Mobile
 * Settings, except `ai.vibex.mobile` itself which is permanently locked to `BLOCKED`.
 */
object VScreenAppPolicy {
    private const val PREFS_NAME = "vibex_phone_app_policy"
    private const val VIBEX_PACKAGE = "ai.vibex.mobile"

    enum class AccessMode(val wireValue: String) {
        ALLOWED("allowed"),
        READ_ONLY("read_only"),
        BLOCKED("blocked");

        companion object {
            fun fromWire(value: String?): AccessMode? = when (value?.trim()?.lowercase()) {
                "allowed", "allow" -> ALLOWED
                "read_only", "readonly", "read-only" -> READ_ONLY
                "blocked", "block", "deny" -> BLOCKED
                else -> null
            }
        }
    }

    data class PolicyDecision(
        val packageName: String,
        val mode: AccessMode,
        val isDefaultBlocked: Boolean,
        val isOverridden: Boolean,
        val locked: Boolean,
        val reason: String?,
    )

    internal val DEFAULT_BLOCKED_PATTERNS = listOf(
        "ai.vibex.mobile",
        "alipay",
        "unionpay",
        "bank",
        "icbc",
        "cmbchina",
        "ccb.",
        "abchina",
        "bankcomm",
        "boc.",
        "wallet",
        "paypal",
        "venmo",
        "cashapp",
        "stripe",
        "1password",
        "agilebits",
        "bitwarden",
        "keepass",
        "lastpass",
        "dashlane",
        "authenticator",
        "authy",
        "packageinstaller",
        "permissioncontroller",
        "vending.billing",
    )

    fun isSelfLocked(packageName: String): Boolean =
        packageName.trim().equals(VIBEX_PACKAGE, ignoreCase = true)

    fun isDefaultBlocked(packageName: String): Boolean {
        val lower = packageName.trim().lowercase()
        if (lower.isEmpty()) return true
        return DEFAULT_BLOCKED_PATTERNS.any { lower.contains(it) }
    }

    fun evaluatePure(packageName: String, overrideWire: String?): PolicyDecision {
        val pkg = packageName.trim()
        if (isSelfLocked(pkg)) {
            return PolicyDecision(
                packageName = pkg,
                mode = AccessMode.BLOCKED,
                isDefaultBlocked = true,
                isOverridden = false,
                locked = true,
                reason = "Vibex cannot be launched inside its own virtual display",
            )
        }
        val defaultBlocked = isDefaultBlocked(pkg)
        val overrideMode = AccessMode.fromWire(overrideWire)
        val effective = overrideMode ?: if (defaultBlocked) AccessMode.BLOCKED else AccessMode.ALLOWED
        val reason = when (effective) {
            AccessMode.BLOCKED -> if (overrideMode == AccessMode.BLOCKED) {
                "Blocked by user app policy"
            } else {
                "Sensitive financial, credential, or system-installer app blocked by default"
            }
            AccessMode.READ_ONLY -> "Read-only by user app policy (AI may observe but not tap or type)"
            AccessMode.ALLOWED -> null
        }
        return PolicyDecision(
            packageName = pkg,
            mode = effective,
            isDefaultBlocked = defaultBlocked,
            isOverridden = overrideMode != null,
            locked = false,
            reason = reason,
        )
    }

    fun resolve(context: Context, packageName: String): PolicyDecision {
        val pkg = packageName.trim()
        if (isSelfLocked(pkg)) {
            return evaluatePure(pkg, null)
        }
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val overrideWire = prefs.getString(pkg, null)
        return evaluatePure(pkg, overrideWire)
    }

    fun setAccessMode(context: Context, packageName: String, modeWire: String): Boolean {
        val pkg = packageName.trim()
        if (pkg.isEmpty() || isSelfLocked(pkg)) return false
        val mode = AccessMode.fromWire(modeWire) ?: return false
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val defaultMode = if (isDefaultBlocked(pkg)) AccessMode.BLOCKED else AccessMode.ALLOWED
        val editor = prefs.edit()
        if (mode == defaultMode) {
            editor.remove(pkg)
        } else {
            editor.putString(pkg, mode.wireValue)
        }
        editor.apply()
        refreshCounts(context)
        return true
    }

    fun resetOverrides(context: Context) {
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .clear()
            .apply()
        refreshCounts(context)
    }

    @Volatile
    private var cachedCounts: Pair<Int, Int> = Pair(0, 0)

    /** Last computed (blocked, read-only) counts; refreshed by [refreshCounts]. */
    fun cachedCounts(): Pair<Int, Int> = cachedCounts

    fun refreshCounts(context: Context) {
        cachedCounts = countSummary(context)
    }

    fun countSummary(context: Context): Pair<Int, Int> {
        val pm = context.applicationContext.packageManager
        val launcherIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val resolved = try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                pm.queryIntentActivities(launcherIntent, PackageManager.ResolveInfoFlags.of(0L))
            } else {
                @Suppress("DEPRECATION")
                pm.queryIntentActivities(launcherIntent, 0)
            }
        } catch (_: Throwable) {
            emptyList()
        }
        val seen = HashSet<String>()
        var blocked = 0
        var readOnly = 0
        for (ri in resolved) {
            val ai = ri.activityInfo?.applicationInfo ?: continue
            val pkg = ai.packageName ?: continue
            if (pkg == context.packageName || !seen.add(pkg)) continue
            val isSystem = (ai.flags and ApplicationInfo.FLAG_SYSTEM) != 0
            val decision = resolve(context, pkg)
            if (isSystem && !decision.isDefaultBlocked && !decision.isOverridden) continue
            when (decision.mode) {
                AccessMode.BLOCKED -> blocked++
                AccessMode.READ_ONLY -> readOnly++
                AccessMode.ALLOWED -> {}
            }
        }
        return Pair(blocked, readOnly)
    }

    internal data class AppOrderKey(
        val label: String,
        val packageName: String,
    )

    internal val STABLE_ORDER_COMPARATOR: Comparator<AppOrderKey> =
        compareBy<AppOrderKey>({ it.label.lowercase() }, { it.packageName.lowercase() })

    fun listPoliciesJson(context: Context): JSONObject {
        val pm = context.applicationContext.packageManager
        val launcherIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val resolved = try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                pm.queryIntentActivities(launcherIntent, PackageManager.ResolveInfoFlags.of(0L))
            } else {
                @Suppress("DEPRECATION")
                pm.queryIntentActivities(launcherIntent, 0)
            }
        } catch (_: Throwable) {
            emptyList()
        }

        data class Row(
            val pkg: String,
            val label: String,
            val decision: PolicyDecision,
            val isSystem: Boolean,
        )

        val seen = HashSet<String>()
        val rows = mutableListOf<Row>()
        for (ri in resolved) {
            val ai = ri.activityInfo?.applicationInfo ?: continue
            val pkg = ai.packageName ?: continue
            if (pkg == context.packageName || !seen.add(pkg)) continue
            val isSystem = (ai.flags and ApplicationInfo.FLAG_SYSTEM) != 0
            val decision = resolve(context, pkg)
            if (isSystem && !decision.isDefaultBlocked && !decision.isOverridden) continue
            val label = try {
                ri.loadLabel(pm)?.toString()?.trim().orEmpty().ifEmpty { pkg }
            } catch (_: Throwable) {
                pkg
            }
            rows.add(Row(pkg, label, decision, isSystem))
        }

        // Keep row order deterministic and independent of access mode so changing
        // an app's policy never causes rows to jump around while editing.
        rows.sortWith { a, b ->
            STABLE_ORDER_COMPARATOR.compare(
                AppOrderKey(a.label, a.pkg),
                AppOrderKey(b.label, b.pkg),
            )
        }

        var blockedCount = 0
        var readOnlyCount = 0
        val arr = JSONArray()
        for (row in rows) {
            when (row.decision.mode) {
                AccessMode.BLOCKED -> blockedCount++
                AccessMode.READ_ONLY -> readOnlyCount++
                AccessMode.ALLOWED -> {}
            }
            arr.put(
                JSONObject().apply {
                    put("package_name", row.pkg)
                    put("label", row.label)
                    put("access_mode", row.decision.mode.wireValue)
                    put("is_default_blocked", row.decision.isDefaultBlocked)
                    put("is_overridden", row.decision.isOverridden)
                    put("locked", row.decision.locked)
                    row.decision.reason?.let { put("reason", it) }
                },
            )
        }
        return JSONObject().apply {
            put("apps", arr)
            put("blocked_count", blockedCount)
            put("read_only_count", readOnlyCount)
            put("total", rows.size)
        }
    }
}
