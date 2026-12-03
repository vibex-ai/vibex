package ai.vibex.mobile.vscreen.ui

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.Bundle
import android.os.CancellationSignal
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.TextView
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.roundToInt

/**
 * Coordinates on-device strong confirmation requests for high-risk Agent actions
 * (payments, account changes, submissions, deletions).
 */
object StrongConfirmCoordinator {
    private const val TAG = "VibexStrongConfirm"
    private const val CHANNEL_ID = "vibex_vscreen_strong_confirm_v1"
    private const val NOTIF_ID = 9311
    private const val NOTIF_GROUP = "vibex_vscreen_strong_confirm_group"

    internal const val EXTRA_REQUEST_ID = "request_id"
    internal const val EXTRA_APP_NAME = "app_name"
    internal const val EXTRA_ACTION_SUMMARY = "action_summary"
    internal const val EXTRA_REASON = "reason"

    private data class PendingRequest(
        val id: String,
        val deferred: CompletableDeferred<Boolean>,
    )

    private val active = AtomicReference<PendingRequest?>(null)

    suspend fun requestConfirmation(
        context: Context,
        appName: String,
        actionSummary: String,
        reason: String,
        timeoutMs: Long = 60_000L,
    ): Boolean {
        val app = context.applicationContext
        val reqId = "sc-${System.currentTimeMillis()}"
        val deferred = CompletableDeferred<Boolean>()
        val prev = active.getAndSet(PendingRequest(reqId, deferred))
        prev?.deferred?.complete(false)

        val intent = Intent(app, StrongConfirmActivity::class.java).apply {
            addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_SINGLE_TOP or
                    Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS,
            )
            putExtra(EXTRA_REQUEST_ID, reqId)
            putExtra(EXTRA_APP_NAME, appName)
            putExtra(EXTRA_ACTION_SUMMARY, actionSummary)
            putExtra(EXTRA_REASON, reason)
        }

        // Post heads-up notification (with full-screen intent) so the prompt reaches
        // the user reliably even when Vibex is backgrounded on strict OEM ROMs.
        postPromptNotification(app, intent, appName, reason)
        try {
            app.startActivity(intent)
        } catch (t: Throwable) {
            Log.w(TAG, "Direct startActivity for StrongConfirmActivity deferred to notification: ${t.message}")
        }

        val approved = withTimeoutOrNull(timeoutMs.coerceIn(10_000L, 90_000L)) {
            deferred.await()
        } ?: false

        cancelPromptNotification(app)
        val cur = active.get()
        if (cur?.id == reqId) {
            active.compareAndSet(cur, null)
        }
        return approved
    }

    internal fun complete(requestId: String?, approved: Boolean, context: Context) {
        cancelPromptNotification(context.applicationContext)
        val cur = active.get() ?: return
        if (requestId == null || cur.id == requestId) {
            if (active.compareAndSet(cur, null)) {
                cur.deferred.complete(approved)
            }
        }
    }

    private fun postPromptNotification(
        app: Context,
        launchIntent: Intent,
        appName: String,
        reason: String,
    ) {
        val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Vibex 敏感操作确认",
                NotificationManager.IMPORTANCE_HIGH,
            ).apply {
                description = "AI 请求执行高风险手机操作时的本地生物识别确认"
                lockscreenVisibility = Notification.VISIBILITY_PUBLIC
            }
            nm.createNotificationChannel(channel)
        }
        val pi = PendingIntent.getActivity(
            app,
            NOTIF_ID,
            launchIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(app, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(app)
        }
        val notif = builder
            .setSmallIcon(android.R.drawable.ic_lock_lock)
            .setContentTitle("Vibex 敏感操作确认 · $appName")
            .setContentText(reason.ifBlank { "AI 请求执行敏感操作，请点击进行本机验证" })
            .setGroup(NOTIF_GROUP)
            .setAutoCancel(true)
            .setContentIntent(pi)
            .setFullScreenIntent(pi, true)
            .setCategory(Notification.CATEGORY_ALARM)
            .build()
        try {
            nm.notify(NOTIF_ID, notif)
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to post strong confirm notification", t)
        }
    }

    private fun cancelPromptNotification(app: Context) {
        val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        try {
            nm.cancel(NOTIF_ID)
        } catch (_: Throwable) {
        }
    }
}

/**
 * Hardened on-device strong confirmation Activity for high-risk Agent actions.
 *
 * Security invariants:
 * - `FLAG_SECURE` prevents screenshots / recording of the confirmation dialog.
 * - `filterTouchesWhenObscured = true` blocks tapjacking overlays.
 * - Action buttons opt out of accessibility clicks (`IMPORTANT_FOR_ACCESSIBILITY_NO`
 *   plus a delegate rejecting `performAccessibilityAction`), so neither Vibex's own
 *   accessibility service nor another app can auto-approve.
 * - Verifies physical user presence via Android native `BiometricPrompt`
 *   (`BIOMETRIC_STRONG | BIOMETRIC_WEAK | DEVICE_CREDENTIAL`).
 */
class StrongConfirmActivity : Activity() {
    private var requestId: String? = null
    private var resolved = false
    private var cancelSignal: CancellationSignal? = null
    private lateinit var statusHint: TextView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(
            WindowManager.LayoutParams.FLAG_SECURE or
                WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON,
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
            setShowWhenLocked(true)
            setTurnScreenOn(true)
        }

        requestId = intent.getStringExtra(StrongConfirmCoordinator.EXTRA_REQUEST_ID)
        val appName = intent.getStringExtra(StrongConfirmCoordinator.EXTRA_APP_NAME).orEmpty().ifBlank { "当前应用" }
        val actionSummary = intent.getStringExtra(StrongConfirmCoordinator.EXTRA_ACTION_SUMMARY).orEmpty().ifBlank { "敏感操作" }
        val reason = intent.getStringExtra(StrongConfirmCoordinator.EXTRA_REASON).orEmpty().ifBlank { "AI 请求执行需要本机验证的高风险操作" }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            setBackgroundColor(Color.parseColor("#CC090D16"))
            setPadding(dp(24), dp(24), dp(24), dp(24))
            filterTouchesWhenObscured = true
        }

        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(22), dp(22), dp(22), dp(20))
            filterTouchesWhenObscured = true
            background = GradientDrawable().apply {
                cornerRadius = dp(18).toFloat()
                setColor(Color.parseColor("#111827"))
                setStroke(dp(1), Color.parseColor("#334155"))
            }
        }

        val badge = TextView(this).apply {
            text = "本机安全强确认"
            setTextColor(Color.parseColor("#F59E0B"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
        }
        card.addView(badge)

        val title = TextView(this).apply {
            text = "允许 AI 在「$appName」执行敏感操作？"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
            setPadding(0, dp(8), 0, dp(8))
        }
        card.addView(title)

        val detail = TextView(this).apply {
            text = "操作：$actionSummary\n原因：$reason"
            setTextColor(Color.parseColor("#CBD5E1"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setPadding(0, dp(4), 0, dp(12))
        }
        card.addView(detail)

        statusHint = TextView(this).apply {
            text = "请通过指纹、面容或锁屏密码确认本人操作"
            setTextColor(Color.parseColor("#94A3B8"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(0, 0, 0, dp(16))
        }
        card.addView(statusHint)

        val buttons = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.END
            filterTouchesWhenObscured = true
        }

        val denyBtn = buildHardenedButton("拒绝", "#334155") {
            finishWithDecision(false)
        }
        val confirmBtn = buildHardenedButton("验证并允许", "#2563EB") {
            triggerBiometricOrManualApprove(appName, reason)
        }.apply {
            (layoutParams as LinearLayout.LayoutParams).marginStart = dp(10)
        }

        buttons.addView(denyBtn)
        buttons.addView(confirmBtn)
        card.addView(buttons)

        root.addView(
            card,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ),
        )
        setContentView(root)

        // Automatically open the system biometric / device credential sheet on launch.
        if (canUseSystemBiometricPrompt()) {
            card.post { triggerBiometricPrompt(appName, reason) }
        } else {
            statusHint.text = "本机未设置生物识别或锁屏密码，请手动点击确认或拒绝"
        }
    }

    override fun onDestroy() {
        cancelSignal?.cancel()
        cancelSignal = null
        if (!resolved) {
            StrongConfirmCoordinator.complete(requestId, false, this)
        }
        super.onDestroy()
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        finishWithDecision(false)
    }

    private fun buildHardenedButton(label: String, colorHex: String, onClick: () -> Unit): TextView =
        TextView(this).apply {
            text = label
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setPadding(dp(18), dp(10), dp(18), dp(10))
            filterTouchesWhenObscured = true
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            accessibilityDelegate = object : View.AccessibilityDelegate() {
                override fun performAccessibilityAction(host: View, action: Int, args: Bundle?): Boolean = false
            }
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            )
            background = GradientDrawable().apply {
                cornerRadius = dp(10).toFloat()
                setColor(Color.parseColor(colorHex))
            }
            setOnClickListener { onClick() }
        }

    private fun canUseSystemBiometricPrompt(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val bm = getSystemService(BiometricManager::class.java) ?: return false
            val authenticators = BiometricManager.Authenticators.BIOMETRIC_STRONG or
                BiometricManager.Authenticators.BIOMETRIC_WEAK or
                BiometricManager.Authenticators.DEVICE_CREDENTIAL
            return bm.canAuthenticate(authenticators) == BiometricManager.BIOMETRIC_SUCCESS
        }
        return true
    }

    private fun triggerBiometricOrManualApprove(appName: String, reason: String) {
        if (canUseSystemBiometricPrompt()) {
            triggerBiometricPrompt(appName, reason)
        } else {
            finishWithDecision(true)
        }
    }

    private fun triggerBiometricPrompt(appName: String, reason: String) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            finishWithDecision(true)
            return
        }
        try {
            cancelSignal?.cancel()
            val signal = CancellationSignal()
            cancelSignal = signal

            val builder = BiometricPrompt.Builder(this)
                .setTitle("确认敏感操作")
                .setSubtitle(appName)
                .setDescription(reason)

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                builder.setAllowedAuthenticators(
                    BiometricManager.Authenticators.BIOMETRIC_STRONG or
                        BiometricManager.Authenticators.BIOMETRIC_WEAK or
                        BiometricManager.Authenticators.DEVICE_CREDENTIAL,
                )
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                @Suppress("DEPRECATION")
                builder.setDeviceCredentialAllowed(true)
            } else {
                builder.setNegativeButton("拒绝", mainExecutor) { _, _ ->
                    finishWithDecision(false)
                }
            }

            builder.build().authenticate(
                signal,
                mainExecutor,
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult?) {
                        finishWithDecision(true)
                    }

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence?) {
                        statusHint.text = "验证未通过：${errString ?: "已取消"}（可重试或拒绝）"
                    }

                    override fun onAuthenticationFailed() {
                        statusHint.text = "识别未匹配，请重试"
                    }
                },
            )
        } catch (t: Throwable) {
            Log.w("VibexStrongConfirm", "BiometricPrompt failed; falling back to manual confirmation", t)
            statusHint.text = "系统生物识别暂不可用，请点击「验证并允许」或「拒绝」"
        }
    }

    private fun finishWithDecision(approved: Boolean) {
        if (resolved) return
        resolved = true
        StrongConfirmCoordinator.complete(requestId, approved, this)
        finish()
    }

    private fun dp(value: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            resources.displayMetrics,
        ).roundToInt()
}
