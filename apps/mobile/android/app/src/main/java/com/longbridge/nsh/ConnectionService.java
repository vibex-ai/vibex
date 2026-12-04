package com.longbridge.nsh;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;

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
    private static final String POWER_LOCK_TAG = "vibex:phone_control";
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

    private PowerManager.WakeLock cpuWakeLock;
    private WifiManager.WifiLock wifiLock;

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

    @Override
    public void onCreate() {
        super.onCreate();
        activeInstance = this;
        ensureChannel(DEFAULT_CHANNEL_NAME, DEFAULT_CHANNEL_DESCRIPTION);
        ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.init(this);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && ACTION_STOP_AI.equals(intent.getAction())) {
            ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.stopAiFromNotification();
            return START_NOT_STICKY;
        }
        String contentText = intent == null
                ? DEFAULT_CONTENT_TEXT
                : nonBlankOrDefault(
                        intent.getStringExtra(EXTRA_CONTENT_TEXT), DEFAULT_CONTENT_TEXT);
        String channelName = intent == null
                ? DEFAULT_CHANNEL_NAME
                : nonBlankOrDefault(
                        intent.getStringExtra(EXTRA_CHANNEL_NAME), DEFAULT_CHANNEL_NAME);
        String channelDescription = intent == null
                ? DEFAULT_CHANNEL_DESCRIPTION
                : nonBlankOrDefault(
                        intent.getStringExtra(EXTRA_CHANNEL_DESCRIPTION),
                        DEFAULT_CHANNEL_DESCRIPTION);
        ensureChannel(channelName, channelDescription);
        Intent open = new Intent(this, MainActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent content = PendingIntent.getActivity(
                this, 0, open, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Intent stopAiIntent = new Intent(this, ConnectionService.class).setAction(ACTION_STOP_AI);
        PendingIntent stopAiPending = PendingIntent.getService(
                this, 1, stopAiIntent, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Notification.Action stopAiAction = new Notification.Action.Builder(
                null, "Stop AI", stopAiPending).build();
        Notification notification = new Notification.Builder(this, CHANNEL_ID)
                .setSmallIcon(android.R.drawable.stat_notify_sync)
                .setContentTitle("Vibex")
                .setContentText(contentText)
                .setCategory(Notification.CATEGORY_SERVICE)
                .setContentIntent(content)
                .addAction(stopAiAction)
                .setOnlyAlertOnce(true)
                .setOngoing(true)
                .setShowWhen(false)
                .build();
        startForeground(NOTIFICATION_ID, notification);
        syncPowerLocks();
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        releasePowerLocks();
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
        super.onTaskRemoved(rootIntent);
    }

    @Override
    public void onDestroy() {
        if (activeInstance == this) {
            activeInstance = null;
        }
        releasePowerLocks();
        ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.onServiceDestroyed();
        stopForeground(STOP_FOREGROUND_REMOVE);
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private synchronized void syncPowerLocks() {
        boolean shouldHold = false;
        try {
            shouldHold = ai.vibex.mobile.vscreen.core.VScreenEngine.INSTANCE.isEnabledByUser(this);
        } catch (Throwable ignored) {
            shouldHold = false;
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
