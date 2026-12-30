package ai.vibex.mobile.live

import ai.vibex.mobile.R
import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ComponentCallbacks
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.annotation.RequiresApi
import com.longbridge.nsh.ConnectionService
import com.longbridge.nsh.MainActivity

/**
 * Renders Android 16+ (API 36) standard Promoted Ongoing Live Updates
 * (`POST_PROMOTED_NOTIFICATIONS` + `android.requestPromotedOngoing` +
 * `setShortCriticalText` + `Notification.ProgressStyle`) so status-bar
 * capsules (including ColorOS Fluid Cloud / OxygenOS Live Alerts), expanded
 * banners, notification shade cards, and lock-screen live cards stay in sync
 * without OEM SDKs.
 *
 * Bot sessions render deterministic state-driven static 3D expression poses
 * (working / needs-you / waiting / celebration / paused) instead of polling
 * `NotificationManager.notify()` on a timer.
 *
 * Shares notification ID [LIVE_ACTIVITY_NOTIFICATION_ID] with
 * [ConnectionService] for single-card foreground attachment.
 */
object LiveActivityController {
    private const val TAG = "VibexLiveActivity"

    const val CHANNEL_LIVE_UPDATES = "vibex_live_updates_v1"
    const val LIVE_ACTIVITY_NOTIFICATION_ID = 0x564259

    const val EXTRA_OPEN_SESSION_ID = "ai.vibex.mobile.extra.LIVE_OPEN_SESSION_ID"
    private const val EXTRA_REQUEST_PROMOTED_ONGOING = "android.requestPromotedOngoing"

    private const val REQ_CODE_OPEN = 91001
    private const val REQ_CODE_OPEN_ACTION = 91002
    private const val REQ_CODE_ALLOW = 91003
    private const val REQ_CODE_DENY = 91004
    private const val REQ_CODE_DISMISS = 91005

    // ProgressStyle segment colors
    private const val COLOR_SEG_COMPLETED = 0xFF16A34A.toInt()
    private const val COLOR_SEG_RUNNING = 0xFF2563EB.toInt()
    private const val COLOR_SEG_WAITING = 0xFFD97706.toInt()
    private const val COLOR_SEG_FAILED = 0xFFDC2626.toInt()
    private const val COLOR_SEG_PENDING_DARK = 0x33FFFFFF
    private const val COLOR_SEG_PENDING_LIGHT = 0x22000000

    /** Active notification handoff returned to [ConnectionService] for single-card attach. */
    data class ActiveLiveCard(
        @JvmField val notificationId: Int,
        @JvmField val notification: Notification,
    )

    private val lock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())

    @Volatile
    private var appContext: Context? = null
    private var iconProvider: LiveActivityIconProvider? = null
    private var lastState: LiveActivityState? = null
    private var lastRenderFingerprint: String? = null
    private var activeNotification: Notification? = null
    private var activeIsOngoing: Boolean = false
    private var lastPostedAtMs: Long = 0L
    private var configCallbacksRegistered: Boolean = false

    private val configCallbacks = object : ComponentCallbacks {
        override fun onConfigurationChanged(newConfig: Configuration) {
            onConfigurationChanged()
        }

        override fun onLowMemory() = Unit
    }

    private val leaseRenewRunnable: Runnable = Runnable {
        val snapshot = synchronized(lock) { lastState } ?: return@Runnable
        if (snapshot.isActive) {
            render(snapshot, forceRepost = true)
        }
    }

    @JvmStatic
    fun init(context: Context) {
        val app = context.applicationContext
        var registerCallbacks = false
        synchronized(lock) {
            if (appContext == null) {
                appContext = app
                iconProvider = LiveActivityIconProvider(app)
            }
            if (!configCallbacksRegistered) {
                configCallbacksRegistered = true
                registerCallbacks = true
            }
        }
        if (registerCallbacks) {
            runCatching { app.registerComponentCallbacks(configCallbacks) }
        }
        ensureChannel(app)
        LiveActivityPlatform.reportSystemStatus(app)
    }

    /**
     * Re-evaluates the posted Live Update card when system night mode or
     * locale changes (even while backgrounded) so themed icons and progress
     * segments never stick on stale light/dark polarity.
     */
    @JvmStatic
    fun onConfigurationChanged() {
        val (ctx, snapshot) = synchronized(lock) { appContext to lastState }
        if (ctx != null) {
            ensureChannel(ctx)
        }
        if (snapshot != null && snapshot.enabled && snapshot.phase != LiveActivityPhase.IDLE) {
            mainHandler.post { render(snapshot, forceRepost = false) }
        }
    }

    /** Shares the singleton icon/3D-avatar cache with [AgentNotificationController]. */
    internal fun sharedIconProvider(context: Context): LiveActivityIconProvider = synchronized(lock) {
        val app = appContext ?: context.applicationContext.also { appContext = it }
        iconProvider ?: LiveActivityIconProvider(app).also { iconProvider = it }
    }

    @JvmStatic
    fun currentActiveNotification(): ActiveLiveCard? = synchronized(lock) {
        val notif = activeNotification ?: return@synchronized null
        if (!activeIsOngoing) return@synchronized null
        ActiveLiveCard(LIVE_ACTIVITY_NOTIFICATION_ID, notif)
    }

    /**
     * Returns true while an ongoing (RUNNING / WAITING) Live Update session is
     * active so [ConnectionService] can hold CPU/Wi-Fi locks strictly while
     * background real-time sync is needed and release them immediately on idle.
     */
    @JvmStatic
    fun hasActiveLiveSession(): Boolean = synchronized(lock) {
        activeIsOngoing && activeNotification != null
    }

    @JvmStatic
    fun onSnapshotJson(payloadJson: String?) {
        if (payloadJson.isNullOrBlank()) return
        val state = LiveActivityState.fromJson(payloadJson) ?: return
        render(state, forceRepost = false)
    }

    /** Refreshes Android Live Updates system permission status when the display wakes. */
    @JvmStatic
    fun onScreenWake() {
        val ctx = synchronized(lock) { appContext } ?: return
        LiveActivityPlatform.reportSystemStatus(ctx)
    }

    @JvmStatic
    fun cancel() {
        val ctx = synchronized(lock) {
            mainHandler.removeCallbacks(leaseRenewRunnable)
            lastState = null
            lastRenderFingerprint = null
            activeNotification = null
            activeIsOngoing = false
            lastPostedAtMs = 0L
            appContext
        } ?: return

        ConnectionService.detachLiveActivityNotification(LIVE_ACTIVITY_NOTIFICATION_ID)
        ConnectionService.refreshPowerLocks()
        val nm = ctx.getSystemService(NotificationManager::class.java) ?: return
        runCatching { nm.cancel(LIVE_ACTIVITY_NOTIFICATION_ID) }
    }

    @SuppressLint("MissingPermission")
    private fun render(state: LiveActivityState, forceRepost: Boolean) {
        val (ctx, icons) = synchronized(lock) {
            val c = appContext ?: return
            val p = iconProvider ?: LiveActivityIconProvider(c).also { iconProvider = it }
            c to p
        }

        if (!state.enabled || state.phase == LiveActivityPhase.IDLE || !LiveActivityPlatform.canPostNotifications(ctx)) {
            cancel()
            return
        }

        ensureChannel(ctx)
        val nowMs = System.currentTimeMillis()
        val isDark = isNightMode(ctx)
        val participants = LiveActivityPresentation.resolveParticipants(state)
        val content = LiveActivityPresentation.buildRenderedContent(state)
        val progressSpec = LiveActivityPresentation.resolveProgressBarSpec(state)
        val actionsSpec = LiveActivityPresentation.resolveActions(state)
        val fingerprint = buildFingerprint(
            state = state,
            participants = participants,
            content = content,
            progressSpec = progressSpec,
            actionsSpec = actionsSpec,
            isDark = isDark,
        )

        val shouldPost = synchronized(lock) {
            val changed = fingerprint != lastRenderFingerprint || activeNotification == null
            val leaseDue = state.isActive &&
                lastPostedAtMs > 0L &&
                (nowMs - lastPostedAtMs) >= LiveActivityPresentation.ACTIVE_RENEW_INTERVAL_MS
            lastState = state
            if (changed || forceRepost || leaseDue) {
                lastRenderFingerprint = fingerprint
                true
            } else {
                false
            }
        }
        if (!shouldPost) return

        val notification = buildNotification(
            context = ctx,
            icons = icons,
            state = state,
            participants = participants,
            content = content,
            progressSpec = progressSpec,
            actionsSpec = actionsSpec,
            isDark = isDark,
            nowMs = nowMs,
        )

        // Detach the foreground service BEFORE transitioning from active -> terminal so
        // Android drops FLAG_FOREGROUND_SERVICE and lets completed/failed cards dismiss cleanly.
        if (!state.isActive) {
            ConnectionService.detachLiveActivityNotification(LIVE_ACTIVITY_NOTIFICATION_ID)
        }

        synchronized(lock) {
            activeNotification = notification
            activeIsOngoing = state.isActive
            lastPostedAtMs = nowMs
            mainHandler.removeCallbacks(leaseRenewRunnable)
            if (state.isActive) {
                mainHandler.postDelayed(leaseRenewRunnable, LiveActivityPresentation.ACTIVE_RENEW_INTERVAL_MS)
            }
        }

        val nm = ctx.getSystemService(NotificationManager::class.java) ?: return
        runCatching {
            nm.notify(LIVE_ACTIVITY_NOTIFICATION_ID, notification)
        }.onFailure { t ->
            Log.w(TAG, "Failed to post Live Update notification", t)
        }

        if (state.isActive) {
            ConnectionService.attachLiveActivityNotification(LIVE_ACTIVITY_NOTIFICATION_ID, notification)
        }
        ConnectionService.refreshPowerLocks()
    }

    private fun buildNotification(
        context: Context,
        icons: LiveActivityIconProvider,
        state: LiveActivityState,
        participants: List<LiveParticipant>,
        content: LiveRenderedContent,
        progressSpec: LiveProgressBarSpec?,
        actionsSpec: LiveActionsSpec,
        isDark: Boolean,
        nowMs: Long,
    ): Notification {
        val smallIcon = icons.smallIcon(participants)
        val largeIcon = icons.largeIcon(
            participants = participants,
            phase = state.phase,
            totalActiveCount = state.totalActiveCount,
            isDark = isDark,
        )
        val accentColor = LiveActivityPresentation.accentColorArgb(state.phase)
        val contentIntent = openSessionPendingIntent(context, state.leadSessionId, REQ_CODE_OPEN)

        val liveClock = LiveActivityPresentation.showsLiveClock(state)
        val timestamp = if (liveClock) {
            state.startedAtMs.takeIf { it > 0L }?.coerceAtMost(nowMs) ?: nowMs
        } else {
            state.endedAtMs.takeIf { it > 0L } ?: nowMs
        }

        val builder = Notification.Builder(context, CHANNEL_LIVE_UPDATES)
            .setSmallIcon(smallIcon)
            .setLargeIcon(largeIcon)
            .setContentTitle(content.title.ifBlank { "Vibex" })
            .setContentText(content.body)
            .setOngoing(state.isActive)
            .setAutoCancel(!state.isActive)
            .setColorized(false)
            .setOnlyAlertOnce(true)
            .setColor(accentColor)
            .setCategory(if (progressSpec != null) Notification.CATEGORY_PROGRESS else Notification.CATEGORY_STATUS)
            .setContentIntent(contentIntent)
            .setWhen(timestamp)
            .setShowWhen(liveClock || !state.isActive)
            .setUsesChronometer(liveClock)

        if (!content.subText.isNullOrBlank()) {
            builder.setSubText(content.subText)
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA) {
            applyApi36PromotedFields(builder, state, content, progressSpec, isDark)
        } else {
            builder.setStyle(Notification.BigTextStyle().bigText(content.expandedBody))
            if (state.isActive && state.plan != null && state.plan.total >= 2 && state.plan.done < state.plan.total) {
                builder.setProgress(state.plan.total, state.plan.done, false)
            }
        }

        val timeoutMs = LiveActivityPresentation.resolveTimeoutMs(state, nowMs)
        if (timeoutMs != null) {
            builder.setTimeoutAfter(timeoutMs)
        }

        if (!state.isActive) {
            builder.setDeleteIntent(dismissPendingIntent(context, state.leadKey, state.leadSessionId))
        }

        applyActions(context, builder, actionsSpec)

        if (!state.lockScreenDetails) {
            val publicBuilder = Notification.Builder(context, CHANNEL_LIVE_UPDATES)
                .setSmallIcon(R.drawable.ic_vibex_notification)
                .setContentTitle(content.redactedTitle.ifBlank { "Vibex" })
                .setContentText(content.redactedBody)
                .setOngoing(state.isActive)
                .setAutoCancel(!state.isActive)
                .setColorized(false)
                .setOnlyAlertOnce(true)
                .setColor(accentColor)
                .setCategory(Notification.CATEGORY_STATUS)
                .setContentIntent(contentIntent)
                .setWhen(timestamp)
                .setShowWhen(liveClock || !state.isActive)
                .setUsesChronometer(liveClock)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA) {
                applyApi36PublicPromotedFields(publicBuilder, state, content)
            }
            builder
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(publicBuilder.build())
        } else {
            builder.setVisibility(Notification.VISIBILITY_PUBLIC)
        }

        val built = builder.build()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA && state.isActive) {
            if (!built.hasPromotableCharacteristics()) {
                Log.w(TAG, "Active Live Update notification lacks API 36 promotable characteristics")
            }
        }
        return built
    }

    @RequiresApi(Build.VERSION_CODES.BAKLAVA)
    private fun applyApi36PublicPromotedFields(
        builder: Notification.Builder,
        state: LiveActivityState,
        content: LiveRenderedContent,
    ) {
        if (state.isActive) {
            builder.addExtras(Bundle().apply { putBoolean(EXTRA_REQUEST_PROMOTED_ONGOING, true) })
        }
        if (!content.redactedChipText.isNullOrBlank()) {
            builder.setShortCriticalText(content.redactedChipText)
        }
    }

    @RequiresApi(Build.VERSION_CODES.BAKLAVA)
    private fun applyApi36PromotedFields(
        builder: Notification.Builder,
        state: LiveActivityState,
        content: LiveRenderedContent,
        progressSpec: LiveProgressBarSpec?,
        isDark: Boolean,
    ) {
        if (state.isActive) {
            builder.addExtras(Bundle().apply { putBoolean(EXTRA_REQUEST_PROMOTED_ONGOING, true) })
        }
        if (!content.chipText.isNullOrBlank()) {
            builder.setShortCriticalText(content.chipText)
        }
        when (progressSpec) {
            is LiveProgressBarSpec.Segmented -> {
                val activeColor = if (state.phase == LiveActivityPhase.WAITING) COLOR_SEG_WAITING else COLOR_SEG_RUNNING
                val pendingColor = if (isDark) COLOR_SEG_PENDING_DARK else COLOR_SEG_PENDING_LIGHT
                val style = Notification.ProgressStyle().setStyledByProgress(false)
                progressSpec.segments.forEachIndexed { idx, kind ->
                    val segColor = when (kind) {
                        LiveProgressSegmentKind.COMPLETED -> COLOR_SEG_COMPLETED
                        LiveProgressSegmentKind.ACTIVE -> activeColor
                        LiveProgressSegmentKind.FAILED -> COLOR_SEG_FAILED
                        LiveProgressSegmentKind.PENDING -> pendingColor
                    }
                    style.addProgressSegment(
                        Notification.ProgressStyle.Segment(LiveActivityPresentation.SEGMENT_UNIT)
                            .setColor(segColor),
                    )
                    if (progressSpec.segments.size <= LiveActivityPresentation.MAX_MILESTONE_POINTS &&
                        idx < progressSpec.segments.lastIndex
                    ) {
                        val ptColor = when (kind) {
                            LiveProgressSegmentKind.COMPLETED -> COLOR_SEG_COMPLETED
                            LiveProgressSegmentKind.FAILED -> COLOR_SEG_FAILED
                            else -> pendingColor
                        }
                        style.addProgressPoint(
                            Notification.ProgressStyle.Point((idx + 1) * LiveActivityPresentation.SEGMENT_UNIT)
                                .setColor(ptColor),
                        )
                    }
                }
                style.setProgress(progressSpec.progress)
                builder.setStyle(style)
            }
            is LiveProgressBarSpec.Continuous -> {
                val activeColor = if (state.phase == LiveActivityPhase.WAITING) COLOR_SEG_WAITING else COLOR_SEG_RUNNING
                builder.setStyle(
                    Notification.ProgressStyle()
                        .setStyledByProgress(true)
                        .addProgressSegment(
                            Notification.ProgressStyle.Segment(progressSpec.total).setColor(activeColor),
                        )
                        .setProgress(progressSpec.done),
                )
            }
            LiveProgressBarSpec.FullSuccess -> {
                builder.setStyle(
                    Notification.ProgressStyle()
                        .setStyledByProgress(false)
                        .addProgressSegment(
                            Notification.ProgressStyle.Segment(LiveActivityPresentation.SEGMENT_UNIT)
                                .setColor(COLOR_SEG_COMPLETED),
                        )
                        .setProgress(LiveActivityPresentation.SEGMENT_UNIT),
                )
            }
            null -> {
                // On Android 16 / ColorOS 16 Fluid Cloud, BigTextStyle expands into a
                // cramped multi-line block. Reserve BigTextStyle for WAITING / FAILED
                // cards where full command/error context matters; keep RUNNING and
                // COMPLETED cards on the clean 3-line native Fluid Cloud template.
                if (state.phase == LiveActivityPhase.WAITING || state.phase == LiveActivityPhase.FAILED) {
                    builder.setStyle(Notification.BigTextStyle().bigText(content.expandedBody))
                }
            }
        }
    }

    private fun applyActions(
        context: Context,
        builder: Notification.Builder,
        spec: LiveActionsSpec,
    ) {
        when (spec) {
            LiveActionsSpec.None -> Unit
            is LiveActionsSpec.Approval -> {
                if (spec.denyEnabled && spec.requestId.isNotBlank()) {
                    val denyPi = permissionActionPendingIntent(
                        context = context,
                        action = LiveActivityActionReceiver.ACTION_DENY,
                        sessionId = spec.sessionId,
                        requestId = spec.requestId,
                        providerOptionId = spec.denyProviderId,
                        requestCode = REQ_CODE_DENY,
                    )
                    val denyBuilder = Notification.Action.Builder(null, spec.denyLabel, denyPi)
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        denyBuilder.setAuthenticationRequired(false)
                    }
                    builder.addAction(denyBuilder.build())
                }
                if (spec.allowOnceEnabled && spec.requestId.isNotBlank()) {
                    val allowPi = permissionActionPendingIntent(
                        context = context,
                        action = LiveActivityActionReceiver.ACTION_ALLOW_ONCE,
                        sessionId = spec.sessionId,
                        requestId = spec.requestId,
                        providerOptionId = spec.allowProviderId,
                        requestCode = REQ_CODE_ALLOW,
                    )
                    val allowBuilder = Notification.Action.Builder(null, spec.allowLabel, allowPi)
                    // Require device unlock before approving; lock-screen redaction
                    // (`publicVersion`) independently strips all actions while locked.
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        allowBuilder.setAuthenticationRequired(true)
                    }
                    builder.addAction(allowBuilder.build())
                }
                if (spec.openEnabled) {
                    val openPi = openSessionPendingIntent(context, spec.sessionId, REQ_CODE_OPEN_ACTION)
                    builder.addAction(Notification.Action.Builder(null, spec.openLabel, openPi).build())
                }
            }
            is LiveActionsSpec.OpenSession -> {
                val openPi = openSessionPendingIntent(context, spec.sessionId, REQ_CODE_OPEN_ACTION)
                builder.addAction(Notification.Action.Builder(null, spec.label, openPi).build())
            }
            is LiveActionsSpec.Terminal -> {
                val openPi = openSessionPendingIntent(context, spec.sessionId, REQ_CODE_OPEN_ACTION)
                builder.addAction(Notification.Action.Builder(null, spec.openLabel, openPi).build())
                val dismissPi = dismissPendingIntent(context, spec.leadKey, spec.sessionId)
                builder.addAction(Notification.Action.Builder(null, spec.dismissLabel, dismissPi).build())
            }
        }
    }

    private fun openSessionPendingIntent(
        context: Context,
        sessionId: String?,
        requestCode: Int,
    ): PendingIntent {
        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            if (!sessionId.isNullOrBlank()) {
                putExtra(EXTRA_OPEN_SESSION_ID, sessionId)
            }
        }
        return PendingIntent.getActivity(
            context,
            requestCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun permissionActionPendingIntent(
        context: Context,
        action: String,
        sessionId: String,
        requestId: String,
        providerOptionId: String?,
        requestCode: Int,
    ): PendingIntent {
        val intent = Intent(context, LiveActivityActionReceiver::class.java).apply {
            this.action = action
            putExtra(LiveActivityActionReceiver.EXTRA_SESSION_ID, sessionId)
            putExtra(LiveActivityActionReceiver.EXTRA_REQUEST_ID, requestId)
            if (!providerOptionId.isNullOrBlank()) {
                putExtra(LiveActivityActionReceiver.EXTRA_PROVIDER_OPTION_ID, providerOptionId)
            }
        }
        return PendingIntent.getBroadcast(
            context,
            requestCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun dismissPendingIntent(
        context: Context,
        leadKey: String,
        sessionId: String?,
    ): PendingIntent {
        val intent = Intent(context, LiveActivityActionReceiver::class.java).apply {
            action = LiveActivityActionReceiver.ACTION_DISMISS
            putExtra(LiveActivityActionReceiver.EXTRA_LEAD_KEY, leadKey)
            if (!sessionId.isNullOrBlank()) {
                putExtra(LiveActivityActionReceiver.EXTRA_SESSION_ID, sessionId)
            }
        }
        return PendingIntent.getBroadcast(
            context,
            REQ_CODE_DISMISS,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun ensureChannel(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        // IMPORTANCE_DEFAULT (silent) is required by Android 16 for Promoted Ongoing Live Updates
        // and ensures lock-screen visibility on Android 12-15 without making sound or vibrating.
        val channel = NotificationChannel(
            CHANNEL_LIVE_UPDATES,
            channelTitle(context),
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = channelDescription(context)
            setShowBadge(false)
            setSound(null, null)
            enableVibration(false)
            lockscreenVisibility = Notification.VISIBILITY_PUBLIC
        }
        nm.createNotificationChannel(channel)
    }

    private fun channelTitle(context: Context): String {
        val lang = LiveCopyLang.fromLocale(context.resources.configuration.locales[0].toLanguageTag())
        return when (lang) {
            LiveCopyLang.ZH_CN -> "实时状态与灵动岛"
            LiveCopyLang.ZH_TW -> "即時狀態與動態膠囊"
            LiveCopyLang.EN -> "Live status updates"
        }
    }

    private fun channelDescription(context: Context): String {
        val lang = LiveCopyLang.fromLocale(context.resources.configuration.locales[0].toLanguageTag())
        return when (lang) {
            LiveCopyLang.ZH_CN -> "在顶部状态胶囊、通知栏与锁屏实时展示运行中的 Agent / Bot 会话与待审批请求"
            LiveCopyLang.ZH_TW -> "在頂部狀態膠囊、通知列與鎖定畫面即時顯示執行中的 Agent / Bot 工作階段與待核准請求"
            LiveCopyLang.EN -> "Shows active Agent and Bot sessions, progress, and pending approvals in the status capsule and lock screen"
        }
    }

    private fun isNightMode(context: Context): Boolean {
        val nightMask = context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK
        return nightMask == Configuration.UI_MODE_NIGHT_YES
    }

    private fun buildFingerprint(
        state: LiveActivityState,
        participants: List<LiveParticipant>,
        content: LiveRenderedContent,
        progressSpec: LiveProgressBarSpec?,
        actionsSpec: LiveActionsSpec,
        isDark: Boolean,
    ): String = listOf(
        state.phase.wireValue,
        state.leadKey,
        state.leadSessionId.orEmpty(),
        state.leadAgentId,
        state.leadAgentName,
        state.leadProjectName,
        state.leadIsBot.toString(),
        state.leadBotId.orEmpty(),
        state.leadBotExpression.orEmpty(),
        state.leadBotAvatarRevision.toString(),
        state.isHeterogeneous.toString(),
        state.lockScreenDetails.toString(),
        state.startedAtMs.toString(),
        state.endedAtMs.toString(),
        state.elapsedMinutes.toString(),
        participants.toString(),
        content.toString(),
        progressSpec.toString(),
        actionsSpec.toString(),
        isDark.toString(),
    ).joinToString("|")
}
