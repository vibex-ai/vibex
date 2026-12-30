package com.longbridge.nsh;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;

import ai.vibex.mobile.NativeHost;
import ai.vibex.mobile.R;
import ai.vibex.mobile.live.LiveActivityController;
import ai.vibex.mobile.live.SingleIslandAttachPolicy;

/**
 * Keeps the process — and the authenticated desktop connection — runnable
 * while the activity is in the background.
 *
 * <p>The Rust app starts it once a runtime is connected and stops it when the
 * connection ends or the app exits; the notification is the system's statement
 * that the app is still working, and its tap returns to the session.
 */
public final class ConnectionService extends Service {
    private static final String CHANNEL_ID = "vibex_connection";
    private static final int NOTIFICATION_ID = 0x564258;
    private static final String POWER_LOCK_TAG = "vibex:connection_keepalive";
    private static final String EXTRA_CONTENT_TEXT =
            "ai.vibex.mobile.extra.CONNECTION_CONTENT_TEXT";
    private static final String EXTRA_CHANNEL_NAME =
            "ai.vibex.mobile.extra.CONNECTION_CHANNEL_NAME";
    private static final String EXTRA_CHANNEL_DESCRIPTION =
            "ai.vibex.mobile.extra.CONNECTION_CHANNEL_DESCRIPTION";
    private static final String DEFAULT_CONTENT_TEXT = "Connected to your desktop";
    private static final String DEFAULT_CHANNEL_NAME = "Vibex connection";
    private static final String DEFAULT_CHANNEL_DESCRIPTION =
            "Keeps the desktop connection alive in the background";

    private static final String ACTION_STOP_AI = "ai.vibex.mobile.action.STOP_AI";
    private static volatile ConnectionService activeInstance;

    private final Object fgLock = new Object();
    private volatile int activeForegroundNotificationId = 0;
    private String lastContentText = DEFAULT_CONTENT_TEXT;
    private String lastChannelName = DEFAULT_CHANNEL_NAME;
    private String lastChannelDescription = DEFAULT_CHANNEL_DESCRIPTION;

    private PowerManager.WakeLock cpuWakeLock;
    private WifiManager.WifiLock wifiLock;
    private BroadcastReceiver screenWakeReceiver;

    public static boolean isRunning() {
        return activeInstance != null;
    }

    public static void ensureRunningIfDesired(Context context) {
        if (isRunning()) {
            refreshPowerLocks();
            return;
        }
        boolean desired = false;
        try {
            desired = NativeHost.nativeConnectionServiceDesired();
        } catch (Throwable ignored) {
            desired = false;
        }
        if (!desired) {
            return;
        }
        String text = DEFAULT_CONTENT_TEXT;
        String channelName = DEFAULT_CHANNEL_NAME;
        String channelDesc = DEFAULT_CHANNEL_DESCRIPTION;
        try {
            text = NativeHost.nativeConnectionServiceText();
            channelName = NativeHost.nativeConnectionServiceChannelName();
            channelDesc = NativeHost.nativeConnectionServiceChannelDescription();
        } catch (Throwable ignored) {
        }
        start(context, text, channelName, channelDesc);
    }

    public static void start(
            Context context,
            String contentText,
            String channelName,
            String channelDescription) {
        Context app = context.getApplicationContext();
        Intent intent = new Intent(app, ConnectionService.class)
                .putExtra(EXTRA_CONTENT_TEXT, nonBlankOrDefault(contentText, DEFAULT_CONTENT_TEXT))
                .putExtra(EXTRA_CHANNEL_NAME, nonBlankOrDefault(channelName, DEFAULT_CHANNEL_NAME))
                .putExtra(
                        EXTRA_CHANNEL_DESCRIPTION,
                        nonBlankOrDefault(channelDescription, DEFAULT_CHANNEL_DESCRIPTION));
        try {
            app.startForegroundService(intent);
        } catch (IllegalStateException ignored) {
            // Android 12+ rejects starting a foreground service while the app
            // is already backgrounded; the next foreground resume will retry.
        }
    }

    public static void stop(Context context) {
        Context app = context.getApplicationContext();
        app.stopService(new Intent(app, ConnectionService.class));
    }

    /**
     * Re-evaluates whether this service should hold CPU and Wi-Fi locks.
     *
     * <p>Called when the user toggles remote phone control so lockscreen
     * keepalive starts or releases immediately without waiting for reconnect.
     */
    public static void refreshPowerLocks() {
        ConnectionService service = activeInstance;
        if (service != null) {
            service.syncPowerLocks();
        }
    }

    /**
     * Attaches this foreground service directly to an active Live Update
     * notification ID so only a single status card / capsule is shown.
     */
    public static void attachLiveActivityNotification(
            int notificationId, Notification notification) {
        ConnectionService service = activeInstance;
        if (service == null || notification == null || notificationId == NOTIFICATION_ID) {
            return;
        }
        service.attachLiveInternal(notificationId, notification);
    }

    /**
     * Detaches this foreground service from [notificationId] before the Live
     * Update transitions to a dismissible terminal state or cancels, restoring
     * the quiet fallback keep-alive banner if the service stays running.
     */
    public static void detachLiveActivityNotification(int notificationId) {
        ConnectionService service = activeInstance;
        if (service == null) {
            return;
        }
        service.detachLiveInternal(notificationId);
    }

    @Override
    public void onCreate() {
        super.onCreate();
        activeInstance = this;
        ensureChannel(DEFAULT_CHANNEL_NAME, DEFAULT_CHANNEL_DESCRIPTION);
        LiveActivityController.init(this);
        ai.vibex.mobile.live.AgentNotificationController.init(this);
        ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.init(this);
        registerScreenWakeReceiver();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && ACTION_STOP_AI.equals(intent.getAction())) {
            ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.stopAiFromNotification();
            return START_STICKY;
        }
        if (intent == null) {
            boolean desired = false;
            try {
                desired = NativeHost.nativeConnectionServiceDesired();
            } catch (Throwable ignored) {
                desired = false;
            }
            if (!desired) {
                stopSelf(startId);
                return START_NOT_STICKY;
            }
        }
        String contentText;
        String channelName;
        String channelDescription;
        if (intent != null) {
            contentText = nonBlankOrDefault(
                    intent.getStringExtra(EXTRA_CONTENT_TEXT), DEFAULT_CONTENT_TEXT);
            channelName = nonBlankOrDefault(
                    intent.getStringExtra(EXTRA_CHANNEL_NAME), DEFAULT_CHANNEL_NAME);
            channelDescription = nonBlankOrDefault(
                    intent.getStringExtra(EXTRA_CHANNEL_DESCRIPTION), DEFAULT_CHANNEL_DESCRIPTION);
        } else {
            String text = DEFAULT_CONTENT_TEXT;
            String name = DEFAULT_CHANNEL_NAME;
            String desc = DEFAULT_CHANNEL_DESCRIPTION;
            try {
                text = NativeHost.nativeConnectionServiceText();
                name = NativeHost.nativeConnectionServiceChannelName();
                desc = NativeHost.nativeConnectionServiceChannelDescription();
            } catch (Throwable ignored) {
            }
            contentText = nonBlankOrDefault(text, DEFAULT_CONTENT_TEXT);
            channelName = nonBlankOrDefault(name, DEFAULT_CHANNEL_NAME);
            channelDescription = nonBlankOrDefault(desc, DEFAULT_CHANNEL_DESCRIPTION);
        }
        synchronized (fgLock) {
            lastContentText = contentText;
            lastChannelName = channelName;
            lastChannelDescription = channelDescription;
        }
        ensureChannel(channelName, channelDescription);
        LiveActivityController.ActiveLiveCard activeLive =
                LiveActivityController.currentActiveNotification();
        if (activeLive != null) {
            boolean attached = startForegroundForId(
                    activeLive.notificationId, activeLive.notification);
            if (attached) {
                synchronized (fgLock) {
                    activeForegroundNotificationId = activeLive.notificationId;
                }
                cancelNotificationQuietly(NOTIFICATION_ID);
                syncPowerLocks();
                return START_STICKY;
            }
        }
        Notification notification = buildFallbackNotification(contentText);
        startForegroundCompat(notification);
        synchronized (fgLock) {
            activeForegroundNotificationId = NOTIFICATION_ID;
        }
        syncPowerLocks();
        return START_STICKY;
    }

    private Notification buildFallbackNotification(String contentText) {
        Intent open = new Intent(this, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent content = PendingIntent.getActivity(
                this, 0, open, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Intent stopAiIntent = new Intent(this, ConnectionService.class).setAction(ACTION_STOP_AI);
        PendingIntent stopAiPending = PendingIntent.getService(
                this, 1, stopAiIntent, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Notification.Action stopAiAction = new Notification.Action.Builder(
                null, "Stop AI", stopAiPending).build();
        return new Notification.Builder(this, CHANNEL_ID)
                .setSmallIcon(R.drawable.ic_vibex_notification)
                .setContentTitle("Vibex")
                .setContentText(contentText)
                .setCategory(Notification.CATEGORY_SERVICE)
                .setContentIntent(content)
                .addAction(stopAiAction)
                .setOnlyAlertOnce(true)
                .setOngoing(true)
                .setShowWhen(false)
                .build();
    }

    private void attachLiveInternal(int notificationId, Notification notification) {
        boolean alreadyAttached;
        synchronized (fgLock) {
            if (activeInstance != this) {
                return;
            }
            alreadyAttached = (activeForegroundNotificationId == notificationId);
            if (!alreadyAttached) {
                if (!startForegroundForId(notificationId, notification)) {
                    return;
                }
                activeForegroundNotificationId = notificationId;
            }
        }
        if (!alreadyAttached) {
            cancelNotificationQuietly(NOTIFICATION_ID);
        }
        syncPowerLocks();
    }

    private void detachLiveInternal(int notificationId) {
        String contentText;
        String channelName;
        String channelDescription;
        synchronized (fgLock) {
            if (activeInstance != this || activeForegroundNotificationId != notificationId) {
                return;
            }
            contentText = lastContentText;
            channelName = lastChannelName;
            channelDescription = lastChannelDescription;
        }
        ensureChannel(channelName, channelDescription);
        Notification fallback = buildFallbackNotification(contentText);
        try {
            startForegroundCompat(fallback);
            synchronized (fgLock) {
                if (activeInstance == this && activeForegroundNotificationId == notificationId) {
                    activeForegroundNotificationId = NOTIFICATION_ID;
                }
            }
        } catch (Throwable ignored) {
            try {
                stopForeground(STOP_FOREGROUND_DETACH);
            } catch (Throwable ignoredStop) {
            }
            synchronized (fgLock) {
                if (activeInstance == this && activeForegroundNotificationId == notificationId) {
                    activeForegroundNotificationId = 0;
                }
            }
        }
        syncPowerLocks();
    }

    private boolean startForegroundForId(int notificationId, Notification notification) {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                int fullType = ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING
                        | ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE;
                try {
                    startForeground(notificationId, notification, fullType);
                    return true;
                } catch (SecurityException ignored) {
                    startForeground(
                            notificationId,
                            notification,
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING);
                    return true;
                }
            }
            startForeground(notificationId, notification);
            return true;
        } catch (Throwable ignored) {
            return false;
        }
    }

    private void cancelNotificationQuietly(int notificationId) {
        try {
            NotificationManager manager = getSystemService(NotificationManager.class);
            if (manager != null) {
                manager.cancel(notificationId);
            }
        } catch (Throwable ignored) {
        }
    }

    private void startForegroundCompat(Notification notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            int fullType = ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING
                    | ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE;
            try {
                startForeground(NOTIFICATION_ID, notification, fullType);
                return;
            } catch (SecurityException ignored) {
                startForeground(
                        NOTIFICATION_ID,
                        notification,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING);
                return;
            }
        }
        startForeground(NOTIFICATION_ID, notification);
    }

    private void registerScreenWakeReceiver() {
        if (screenWakeReceiver != null) {
            return;
        }
        screenWakeReceiver = new BroadcastReceiver() {
            @Override
            public void onReceive(Context context, Intent intent) {
                syncPowerLocks();
                LiveActivityController.onScreenWake();
                try {
                    NativeHost.nativeConnectionWake();
                } catch (Throwable ignored) {
                }
            }
        };
        IntentFilter filter = new IntentFilter();
        filter.addAction(Intent.ACTION_SCREEN_ON);
        filter.addAction(Intent.ACTION_USER_PRESENT);
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                registerReceiver(screenWakeReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
            } else {
                registerReceiver(screenWakeReceiver, filter);
            }
        } catch (Throwable ignored) {
            screenWakeReceiver = null;
        }
    }

    private void unregisterScreenWakeReceiver() {
        if (screenWakeReceiver != null) {
            try {
                unregisterReceiver(screenWakeReceiver);
            } catch (Throwable ignored) {
            }
            screenWakeReceiver = null;
        }
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        releasePowerLocks();
        LiveActivityController.cancel();
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
        super.onTaskRemoved(rootIntent);
    }

    @Override
    public void onDestroy() {
        boolean detachLive;
        synchronized (fgLock) {
            int fgId = activeForegroundNotificationId;
            detachLive = SingleIslandAttachPolicy.INSTANCE.shouldDetachOnStop(
                    fgId == 0 ? null : fgId, NOTIFICATION_ID);
            activeForegroundNotificationId = 0;
            if (activeInstance == this) {
                activeInstance = null;
            }
        }
        unregisterScreenWakeReceiver();
        releasePowerLocks();
        ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.onServiceDestroyed();
        stopForeground(detachLive ? STOP_FOREGROUND_DETACH : STOP_FOREGROUND_REMOVE);
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private synchronized void syncPowerLocks() {
        boolean shouldHold = LiveActivityController.hasActiveLiveSession();
        if (!shouldHold) {
            try {
                shouldHold = ai.vibex.mobile.vscreen.core.VScreenEngine.INSTANCE.isEnabledByUser(this);
            } catch (Throwable ignored) {
                shouldHold = false;
            }
        }
        if (shouldHold) {
            acquirePowerLocks();
        } else {
            releasePowerLocks();
        }
    }

    @SuppressWarnings("deprecation")
    private synchronized void acquirePowerLocks() {
        try {
            if (cpuWakeLock == null) {
                PowerManager pm = (PowerManager) getSystemService(Context.POWER_SERVICE);
                if (pm != null) {
                    cpuWakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, POWER_LOCK_TAG);
                    cpuWakeLock.setReferenceCounted(false);
                }
            }
            if (cpuWakeLock != null && !cpuWakeLock.isHeld()) {
                cpuWakeLock.acquire();
            }
        } catch (Throwable ignored) {
        }
        try {
            if (wifiLock == null) {
                WifiManager wm = (WifiManager) getApplicationContext()
                        .getSystemService(Context.WIFI_SERVICE);
                if (wm != null) {
                    int mode = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                            ? WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                            : WifiManager.WIFI_MODE_FULL_HIGH_PERF;
                    wifiLock = wm.createWifiLock(mode, POWER_LOCK_TAG);
                    wifiLock.setReferenceCounted(false);
                }
            }
            if (wifiLock != null && !wifiLock.isHeld()) {
                wifiLock.acquire();
            }
        } catch (Throwable ignored) {
        }
    }

    private synchronized void releasePowerLocks() {
        try {
            if (cpuWakeLock != null && cpuWakeLock.isHeld()) {
                cpuWakeLock.release();
            }
        } catch (Throwable ignored) {
        }
        try {
            if (wifiLock != null && wifiLock.isHeld()) {
                wifiLock.release();
            }
        } catch (Throwable ignored) {
        }
    }

    private void ensureChannel(String name, String description) {
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (manager == null) {
            return;
        }
        NotificationChannel channel = new NotificationChannel(
                CHANNEL_ID, name, NotificationManager.IMPORTANCE_LOW);
        channel.setDescription(description);
        channel.setShowBadge(false);
        manager.createNotificationChannel(channel);
    }

    private static String nonBlankOrDefault(String value, String fallback) {
        return value != null && !value.trim().isEmpty() ? value : fallback;
    }
}
