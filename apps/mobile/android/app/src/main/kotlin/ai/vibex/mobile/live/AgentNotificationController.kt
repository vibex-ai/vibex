package ai.vibex.mobile.live

import ai.vibex.mobile.R
import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.os.Build
import android.util.Log
import com.longbridge.nsh.MainActivity
import java.util.concurrent.ConcurrentHashMap

/**
 * Renders rich native Android notifications for discrete Agent & Bot events
 * (approvals, input prompts, turn completions, failures, and quota notices)
 * using the same high-craft Agent brand marks and volumetric 3D Bot avatars as
 * [LiveActivityController].
 */
object AgentNotificationController {
    private const val TAG = "VibexAgentNotif"

    const val CHANNEL_ATTENTION = "vibex_agent_attention_v1"
    const val CHANNEL_UPDATES = "vibex_agent_updates_v1"
    private const val GROUP_KEY_EVENTS = "ai.vibex.mobile.group.AGENT_EVENTS"
    private const val SUMMARY_NOTIFICATION_ID = 0x564300
    private const val NOTIF_ID_BASE = 0x564400
    private const val NOTIF_ID_SPAN = 4096

    private val lock = Any()

    @Volatile
    private var appContext: Context? = null

    /** Maps `sessionId -> set of posted Android notification IDs` for clean auto-cancellation. */
    private val sessionNotifIds = ConcurrentHashMap<String, MutableSet<Int>>()

    @JvmStatic
    fun init(context: Context) {
        val app = context.applicationContext
        synchronized(lock) {
            if (appContext == null) {
                appContext = app
            }
        }
        ensureChannels(app)
    }

    @JvmStatic
    fun onPayloadJson(payloadJson: String?) {
        if (payloadJson.isNullOrBlank()) return
        val state = AgentNotificationState.fromJson(payloadJson) ?: return
        post(state)
    }

    @JvmStatic
    fun cancelForSession(sessionId: String?) {
        val sid = sessionId?.trim().orEmpty()
        if (sid.isEmpty()) return
        val ctx = appContext ?: return
        val ids = sessionNotifIds.remove(sid) ?: return
        val nm = ctx.getSystemService(NotificationManager::class.java) ?: return
        ids.forEach { id ->
            runCatching { nm.cancel(id) }
        }
        if (sessionNotifIds.isEmpty()) {
            runCatching { nm.cancel(SUMMARY_NOTIFICATION_ID) }
        }
    }

    @SuppressLint("MissingPermission")
    private fun post(state: AgentNotificationState) {
        val ctx = appContext ?: return
        if (!LiveActivityPlatform.canPostNotifications(ctx)) return
        ensureChannels(ctx)

        val nm = ctx.getSystemService(NotificationManager::class.java) ?: return
        val icons = LiveActivityController.sharedIconProvider(ctx)
        val isDark = isNightMode(ctx)
        val participant = state.toParticipant()
        val participants = listOf(participant)
        val visualPhase = state.toVisualPhase()

        val smallIcon = icons.smallIcon(participants, botFrameIndex = 0)
        val largeIcon = icons.largeIcon(
            participants = participants,
            phase = visualPhase,
            totalActiveCount = 1,
            isDark = isDark,
            botFrameIndex = 0,
        )
        val accentColor = LiveActivityPresentation.accentColorArgb(visualPhase)
        val notifId = notificationIdFor(state)
        val channelId = if (state.isHighPriority) CHANNEL_ATTENTION else CHANNEL_UPDATES
        val openPi = openSessionPendingIntent(ctx, state.sessionId, notifId)

        val builder = Notification.Builder(ctx, channelId)
            .setSmallIcon(smallIcon)
            .setLargeIcon(largeIcon)
            .setContentTitle(state.title.ifBlank { "Vibex" })
            .setContentText(state.body)
            .setStyle(Notification.BigTextStyle().bigText(state.expandedBody.ifBlank { state.body }))
            .setAutoCancel(true)
            .setColor(accentColor)
            .setCategory(if (state.isHighPriority) Notification.CATEGORY_MESSAGE else Notification.CATEGORY_STATUS)
            .setContentIntent(openPi)
            .setWhen(System.currentTimeMillis())
            .setShowWhen(true)
            .setGroup(GROUP_KEY_EVENTS)

        if (!state.subText.isNullOrBlank()) {
            builder.setSubText(state.subText)
        }

        applyActions(ctx, builder, state, notifId)

        if (!state.lockScreenDetails) {
            val lang = LiveCopyLang.fromLocale(state.locale)
            val redactedTitle = when (state.kind) {
                "approval" -> tr(lang, "Approval needed", "有待审批操作", "有待核准操作")
                "input" -> tr(lang, "Reply needed", "有待回复消息", "有待回覆訊息")
                "failed" -> tr(lang, "Session needs attention", "会话需要处理", "工作階段需要處理")
                "quota" -> tr(lang, "Quota notice", "配额提醒", "配額提醒")
                else -> tr(lang, "Turn completed", "任务已完成", "任務已完成")
            }
            val redactedBody = tr(lang, "Unlock to view in Vibex", "解锁后在 Vibex 中查看", "解鎖後在 Vibex 中查看")
            val publicVersion = Notification.Builder(ctx, channelId)
                .setSmallIcon(R.drawable.ic_vibex_notification)
                .setContentTitle(redactedTitle)
                .setContentText(redactedBody)
                .setColor(accentColor)
                .setAutoCancel(true)
                .setContentIntent(openPi)
                .build()
            builder
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(publicVersion)
        } else {
            builder.setVisibility(Notification.VISIBILITY_PUBLIC)
        }

        if (state.sessionId.isNotBlank()) {
            val bucket = sessionNotifIds.computeIfAbsent(state.sessionId) { ConcurrentHashMap.newKeySet() }
            bucket.add(notifId)
        }

        runCatching {
            nm.notify(notifId, builder.build())
            postGroupSummaryIfNeeded(ctx, nm, state.locale)
        }.onFailure { t ->
            Log.w(TAG, "Failed to post Agent notification", t)
        }
    }

    private fun applyActions(
        context: Context,
        builder: Notification.Builder,
        state: AgentNotificationState,
        notifId: Int,
    ) {
        val lang = LiveCopyLang.fromLocale(state.locale)
        val approval = state.approval
        if (state.kind == "approval" && approval != null && !approval.isQuestion && approval.requestId.isNotBlank()) {
            if (approval.denyAvailable) {
                val denyLabel = approval.denyLabel?.takeIf { it.isNotBlank() }
                    ?: tr(lang, "Deny", "拒绝", "拒絕")
                val denyPi = permissionActionPendingIntent(
                    context = context,
                    action = LiveActivityActionReceiver.ACTION_DENY,
                    sessionId = approval.sessionId.ifBlank { state.sessionId },
                    requestId = approval.requestId,
                    providerOptionId = approval.denyProviderId,
                    requestCode = notifId * 3 + 1,
                )
                val denyBuilder = Notification.Action.Builder(null, denyLabel, denyPi)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    denyBuilder.setAuthenticationRequired(false)
                }
                builder.addAction(denyBuilder.build())
            }
            if (approval.allowOnceAvailable) {
                val allowLabel = approval.allowLabel?.takeIf { it.isNotBlank() }
                    ?: tr(lang, "Allow once", "允许一次", "允許一次")
                val allowPi = permissionActionPendingIntent(
                    context = context,
                    action = LiveActivityActionReceiver.ACTION_ALLOW_ONCE,
                    sessionId = approval.sessionId.ifBlank { state.sessionId },
                    requestId = approval.requestId,
                    providerOptionId = approval.allowProviderId,
                    requestCode = notifId * 3 + 2,
                )
                val allowBuilder = Notification.Action.Builder(null, allowLabel, allowPi)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    allowBuilder.setAuthenticationRequired(true)
                }
                builder.addAction(allowBuilder.build())
            }
        }
        if (state.sessionId.isNotBlank()) {
            val openLabel = tr(lang, "Open", "查看", "查看")
            val openPi = openSessionPendingIntent(context, state.sessionId, notifId * 3 + 3)
            builder.addAction(Notification.Action.Builder(null, openLabel, openPi).build())
        }
    }

    @SuppressLint("MissingPermission")
    private fun postGroupSummaryIfNeeded(
        context: Context,
        nm: NotificationManager,
        locale: String,
    ) {
        val totalPosted = sessionNotifIds.values.sumOf { it.size }
        if (totalPosted < 2) return
        val lang = LiveCopyLang.fromLocale(locale)
        val summaryTitle = tr(lang, "Vibex updates", "Vibex 动态", "Vibex 動態")
        val summaryText = when (lang) {
            LiveCopyLang.ZH_CN -> "$totalPosted 条会话提醒"
            LiveCopyLang.ZH_TW -> "$totalPosted 則工作階段提醒"
            LiveCopyLang.EN -> "$totalPosted session updates"
        }
        val openPi = openSessionPendingIntent(context, null, SUMMARY_NOTIFICATION_ID)
        val summary = Notification.Builder(context, CHANNEL_UPDATES)
            .setSmallIcon(R.drawable.ic_vibex_notification)
            .setContentTitle(summaryTitle)
            .setContentText(summaryText)
            .setGroup(GROUP_KEY_EVENTS)
            .setGroupSummary(true)
            .setAutoCancel(true)
            .setContentIntent(openPi)
            .build()
        nm.notify(SUMMARY_NOTIFICATION_ID, summary)
    }

    private fun notificationIdFor(state: AgentNotificationState): Int {
        // Coalesce repeated notifications per (sessionId, kind) so one session does
        // not pile up redundant cards in the shade.
        val key = if (state.sessionId.isNotBlank()) {
            "${state.sessionId}|${state.kind}"
        } else {
            state.notificationId.ifBlank { state.title }
        }
        val bucket = (key.hashCode() and 0x7FFFFFFF) % NOTIF_ID_SPAN
        return NOTIF_ID_BASE + bucket
    }

    private fun openSessionPendingIntent(
        context: Context,
        sessionId: String?,
        requestCode: Int,
    ): PendingIntent {
        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            if (!sessionId.isNullOrBlank()) {
                putExtra(LiveActivityController.EXTRA_OPEN_SESSION_ID, sessionId)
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

    private fun ensureChannels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        val lang = LiveCopyLang.fromLocale(context.resources.configuration.locales[0].toLanguageTag())

        val attention = NotificationChannel(
            CHANNEL_ATTENTION,
            tr(lang, "Approvals & alerts", "待审批与异常提醒", "待核准與異常提醒"),
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = tr(
                lang,
                "High-priority prompts when an Agent or Bot needs approval, input, or failed",
                "当 Agent 或 Bot 需要审批、回复或执行出错时弹出提醒",
                "當 Agent 或 Bot 需要核准、回覆或執行出錯時彈出提醒",
            )
            lockscreenVisibility = Notification.VISIBILITY_PUBLIC
        }

        val updates = NotificationChannel(
            CHANNEL_UPDATES,
            tr(lang, "Task completions", "任务完成与动态", "任務完成與動態"),
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = tr(
                lang,
                "Notifies when background Agent or Bot turns finish",
                "后台 Agent 或 Bot 回合完成与配额变更提醒",
                "背景 Agent 或 Bot 回合完成與配額變更提醒",
            )
            lockscreenVisibility = Notification.VISIBILITY_PUBLIC
        }

        nm.createNotificationChannel(attention)
        nm.createNotificationChannel(updates)
    }

    private fun isNightMode(context: Context): Boolean {
        val nightMask = context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK
        return nightMask == Configuration.UI_MODE_NIGHT_YES
    }

    private fun tr(lang: LiveCopyLang, en: String, zhCn: String, zhTw: String): String = when (lang) {
        LiveCopyLang.EN -> en
        LiveCopyLang.ZH_CN -> zhCn
        LiveCopyLang.ZH_TW -> zhTw
    }
}
