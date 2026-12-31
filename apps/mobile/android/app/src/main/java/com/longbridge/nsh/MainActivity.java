package com.longbridge.nsh;

import android.app.Activity;
import android.app.DownloadManager;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Environment;
import android.net.Uri;
import android.provider.MediaStore;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;

import ai.vibex.mobile.NativeHost;

import androidx.core.content.FileProvider;

import java.io.File;

/**
 * The Vibex host: mounts the Rust app into an {@link NshView} and lends it the
 * phone's camera for pairing QR codes.
 *
 * <p>The app asks for the scanner through a small polled queue
 * ({@link NativeHost#nativeTakeHostRequest()}), and the result goes back with
 * {@link NativeHost#nativeScanResult(String)}. Everything else — the session
 * shell, discovery and the photo fallback — lives in the Rust app.
 */
public final class MainActivity extends Activity {
    private static final int SCAN_REQUEST = 42;
    private static final int CAMERA_REQUEST = 43;
    private static final int CAMERA_PERMISSION_REQUEST = 44;
    private static final int NOTIFICATION_PERMISSION_REQUEST = 45;
    private static final int TABLET_MIN_SMALLEST_WIDTH_DP = 600;
    private static final int HTML_SHEET_WIDE_BREAKPOINT_DP = 680;
    private static final int HTML_SHEET_MAX_WIDTH_DP = 720;

    private NshView view;
    private LanDiscovery lanDiscovery;
    private ai.vibex.mobile.VoiceInputController voiceInput;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private boolean scanning;
    private String cameraPath;
    private long updateDownloadId = -1;
    private String updateApkPath;
    private BroadcastReceiver updateReceiver;
    private ConnectivityManager connectivityManager;
    private ConnectivityManager.NetworkCallback networkCallback;
    private final Object networkLock = new Object();
    private boolean hasObservedNetwork;
    private Network activeNetwork;
    private int activeTransportMask = -1;
    private boolean activeValidated;
    private android.app.Dialog htmlSheetDialog;
    private android.webkit.WebView htmlSheetWebView;
    private String htmlSheetSurfaceId;

    private final Runnable poll = new Runnable() {
        @Override
        public void run() {
            int request;
            while ((request = NativeHost.nativeTakeHostRequest()) != 0) {
                if (request == 1 && !scanning) {
                    scanning = true;
                    openScanner();
                } else if (request == 2) {
                    lanDiscovery.start();
                } else if (request == 3) {
                    lanDiscovery.stop();
                } else if (request == 4) {
                    openCamera();
                } else if (request == 5) {
                    openAppSettings();
                } else if (request == 6 && voiceInput != null) {
                    voiceInput.start(MainActivity.this, true);
                } else if (request == 7 && voiceInput != null) {
                    voiceInput.stop();
                } else if (request == 8 && voiceInput != null) {
                    voiceInput.cancel();
                } else if (request == 9 && voiceInput != null) {
                    voiceInput.start(MainActivity.this, false);
                } else if (request == 10) {
                    ai.vibex.mobile.live.LiveActivityPlatform.openPromotionSettings(
                            MainActivity.this, NOTIFICATION_PERMISSION_REQUEST);
                } else if (request == 11) {
                    ai.vibex.mobile.live.LiveActivityPlatform.openBackgroundKeepaliveSettings(
                            MainActivity.this);
                } else if (request == 12) {
                    ai.vibex.mobile.live.LiveActivityPlatform.requestNotificationPermission(
                            MainActivity.this, NOTIFICATION_PERMISSION_REQUEST);
                }
            }
            String updateUrl = NativeHost.nativeTakeUpdateUrl();
            if (updateUrl != null) {
                downloadUpdate(updateUrl);
            }
            String htmlSheetJson = NativeHost.nativeTakeHtmlSheetJson();
            if (htmlSheetJson != null) {
                openSandboxedHtmlSheet(htmlSheetJson);
            }
            String htmlBridgeRepliesJson = NativeHost.nativeTakeHtmlSheetBridgeRepliesJson();
            if (htmlBridgeRepliesJson != null) {
                deliverHtmlSheetBridgeReplies(htmlBridgeRepliesJson);
            }
            int connectionService = NativeHost.nativeTakeConnectionService();
            if (connectionService == 1) {
                ConnectionService.start(
                        MainActivity.this,
                        NativeHost.nativeConnectionServiceText(),
                        NativeHost.nativeConnectionServiceChannelName(),
                        NativeHost.nativeConnectionServiceChannelDescription());
            } else if (connectionService == 0) {
                ConnectionService.stop(MainActivity.this);
            }
            int awake = NativeHost.nativeTakeKeepScreenOn();
            if (awake == 1) {
                getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else if (awake == 0) {
                getWindow().clearFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
            handler.postDelayed(this, 32);
        }
    };

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        syncOrientationForScreenSize(getResources().getConfiguration());
        DevActivity.edgeToEdge(this);
        NativeHost.nativeSetDeviceName(android.os.Build.MODEL);
        NativeHost.nativeSetScannerAvailable(true);
        NativeHost.nativeSetCameraAvailable(true);
        NativeHost.nativeSetDiscoveryAvailable(true);
        voiceInput = new ai.vibex.mobile.VoiceInputController(this);
        NativeHost.nativeSetVoiceCapabilities(
                voiceInput.hasSystemSpeechRecognizer(),
                voiceInput.hasMicrophone());
        ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.attachActivity(this);
        ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.init(getApplicationContext());
        ai.vibex.mobile.live.LiveActivityController.init(getApplicationContext());
        ai.vibex.mobile.live.AgentNotificationController.init(getApplicationContext());
        lanDiscovery = new LanDiscovery(this, NativeHost::nativeDiscoveryEvent);
        // Made again for a configuration change it does not take as it runs —
        // an overlay changing its resources, such as the navigation mode or
        // the wallpaper's colors — the activity takes over the app that was
        // already running instead of starting a second one. Without this the
        // new activity built a fresh NshView and the session, the draft and
        // every open surface went with the old one.
        Object last = getLastNonConfigurationInstance();
        if (last instanceof Kept) {
            Kept kept = (Kept) last;
            view = kept.view;
            // Its views and the windows it shows over the activity come back
            // as they were, and it hears the new activity's environment.
            view.enterActivity(this);
            DevActivity.systemBars(this);
        } else {
            // A `MutableContextWrapper`, so the view can move to the activity
            // the system makes next: `NshView.canMove` is false for a view
            // built on the activity itself, and nothing would be kept.
            view = new NshView(new android.content.MutableContextWrapper(this));
            view.setAppErrorListener(err -> {
                String msg = "nsh app error (" + err.kind + ", fatal=" + err.isFatal() + "): " + err.message;
                if (err.stack != null && !err.stack.isEmpty()) {
                    msg = msg + "\n" + err.stack;
                }
                android.util.Log.e("Vibex", msg);
            });
            view.useStandaloneLimits();
            setContentView(view);
            if (state == null) {
                view.handleUrlSchemeIntent(getIntent());
                readSharedText(getIntent());
                readShortcut(getIntent());
                readLiveActivityIntent(getIntent());
            }
            view.runRustApp("nsh");
            DevActivity.systemBars(this);
        }
        updateReceiver = new BroadcastReceiver() {
            @Override
            public void onReceive(Context context, Intent intent) {
                long id = intent.getLongExtra(DownloadManager.EXTRA_DOWNLOAD_ID, -1);
                if (id == updateDownloadId && updateApkPath != null) {
                    installApk(updateApkPath);
                }
            }
        };
        IntentFilter downloads = new IntentFilter(DownloadManager.ACTION_DOWNLOAD_COMPLETE);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.TIRAMISU) {
            // Android 13+ requires an explicit export flag at registration time;
            // the download manager's broadcast is a system broadcast, so the
            // receiver stays unexported.
            registerReceiver(updateReceiver, downloads, Context.RECEIVER_NOT_EXPORTED);
        } else {
            registerReceiver(updateReceiver, downloads);
        }
        registerNetworkCallback();
        handler.post(poll);
    }

    private void registerNetworkCallback() {
        ConnectivityManager manager =
                (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
        if (manager == null) {
            return;
        }
        connectivityManager = manager;
        networkCallback = new ConnectivityManager.NetworkCallback() {
            @Override
            public void onAvailable(Network network) {
                NetworkCapabilities caps = null;
                try {
                    caps = manager.getNetworkCapabilities(network);
                } catch (Exception ignored) {
                }
                int mask = caps != null ? transportMask(caps) : -1;
                boolean validated = caps != null
                        && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED);
                boolean notify = false;
                synchronized (networkLock) {
                    if (!hasObservedNetwork) {
                        hasObservedNetwork = true;
                        activeNetwork = network;
                        activeTransportMask = mask;
                        activeValidated = validated;
                    } else if (!network.equals(activeNetwork)) {
                        activeNetwork = network;
                        activeTransportMask = mask;
                        activeValidated = validated;
                        notify = true;
                    }
                }
                if (notify) {
                    NativeHost.nativeNetworkChanged();
                }
            }

            @Override
            public void onCapabilitiesChanged(Network network, NetworkCapabilities caps) {
                int mask = transportMask(caps);
                boolean validated =
                        caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED);
                boolean notify = false;
                synchronized (networkLock) {
                    if (!hasObservedNetwork) {
                        hasObservedNetwork = true;
                        activeNetwork = network;
                        activeTransportMask = mask;
                        activeValidated = validated;
                    } else if (!network.equals(activeNetwork)) {
                        activeNetwork = network;
                        activeTransportMask = mask;
                        activeValidated = validated;
                        notify = true;
                    } else if (activeTransportMask == -1) {
                        activeTransportMask = mask;
                        activeValidated = validated;
                    } else {
                        boolean transportChanged = mask != activeTransportMask;
                        activeTransportMask = mask;
                        activeValidated = validated;
                        // Only notify when the underlying transport medium
                        // actually changed on the same network handle (e.g. VPN
                        // layered/unlayered). Doze/unlock validation flaps on an
                        // unchanged active network must not trigger spurious
                        // socket resets; `onResume` already wakes liveness probes.
                        notify = transportChanged;
                    }
                }
                if (notify) {
                    NativeHost.nativeNetworkChanged();
                }
            }

            @Override
            public void onLost(Network network) {
                synchronized (networkLock) {
                    if (network.equals(activeNetwork)) {
                        activeNetwork = null;
                        activeTransportMask = -1;
                        activeValidated = false;
                    }
                }
            }
        };
        try {
            manager.registerDefaultNetworkCallback(networkCallback);
        } catch (Exception ignored) {
            networkCallback = null;
        }
    }

    private void unregisterNetworkCallback() {
        if (connectivityManager != null && networkCallback != null) {
            try {
                connectivityManager.unregisterNetworkCallback(networkCallback);
            } catch (Exception ignored) {
            }
            networkCallback = null;
        }
    }

    private static int transportMask(NetworkCapabilities caps) {
        int mask = 0;
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) {
            mask |= 1;
        }
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) {
            mask |= 2;
        }
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) {
            mask |= 4;
        }
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) {
            mask |= 8;
        }
        return mask;
    }

    private void openScanner() {
        startActivityForResult(new Intent(this, ScannerActivity.class), SCAN_REQUEST);
    }

    private void openSandboxedHtmlSheet(String rawJson) {
        if (isFinishing() || isDestroyed()) {
            return;
        }
        try {
            org.json.JSONObject obj = new org.json.JSONObject(rawJson);
            final String surfaceId = obj.optString("surfaceId", "");
            final int revision = obj.optInt("revision", 1);
            String title = obj.optString("title", "Agent Canvas");
            if (title.trim().isEmpty()) {
                title = "Agent Canvas";
            }
            String originLabel = obj.optString("originLabel", "").trim();
            final boolean isMcpApp = originLabel.startsWith("MCP");
            String headerTitle = originLabel.isEmpty() ? title : (originLabel + " · " + title);
            final String html = obj.optString("html", "");
            if (html.isEmpty()) {
                return;
            }
            if (htmlSheetDialog != null && htmlSheetDialog.isShowing()) {
                htmlSheetDialog.dismiss();
            }

            final boolean isDark =
                    (getResources().getConfiguration().uiMode
                                    & android.content.res.Configuration.UI_MODE_NIGHT_MASK)
                            == android.content.res.Configuration.UI_MODE_NIGHT_YES;
            final int bgColor = isDark ? 0xFF14161A : 0xFFFFFFFF;
            final int headerBg = isDark ? 0xFF1C1F26 : 0xFFF5F6F8;
            final int textColor = isDark ? 0xFFF3F4F6 : 0xFF111827;
            final int borderColor = isDark ? 0xFF2D313B : 0xFFE5E7EB;
            final float density = getResources().getDisplayMetrics().density;

            final android.app.Dialog dialog =
                    new android.app.Dialog(this, android.R.style.Theme_DeviceDefault_NoActionBar);

            android.widget.LinearLayout root = new android.widget.LinearLayout(this);
            root.setOrientation(android.widget.LinearLayout.VERTICAL);
            root.setBackgroundColor(bgColor);

            android.widget.LinearLayout header = new android.widget.LinearLayout(this);
            header.setOrientation(android.widget.LinearLayout.HORIZONTAL);
            header.setGravity(android.view.Gravity.CENTER_VERTICAL);
            header.setBackgroundColor(headerBg);
            final int padH = Math.round(16 * density);
            final int padV = Math.round(10 * density);
            header.setPadding(padH, padV, padH, padV);

            android.widget.TextView titleView = new android.widget.TextView(this);
            titleView.setText(headerTitle);
            titleView.setTextColor(textColor);
            titleView.setTextSize(android.util.TypedValue.COMPLEX_UNIT_SP, 16);
            titleView.setTypeface(android.graphics.Typeface.DEFAULT_BOLD);
            titleView.setSingleLine(true);
            titleView.setEllipsize(android.text.TextUtils.TruncateAt.END);
            android.widget.LinearLayout.LayoutParams titleLp =
                    new android.widget.LinearLayout.LayoutParams(
                            0, android.view.ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            titleLp.setMarginEnd(Math.round(12 * density));
            header.addView(titleView, titleLp);

            android.widget.TextView closeBtn = new android.widget.TextView(this);
            String closeLabel = tr("Close", "关闭", "關閉");
            closeBtn.setText(closeLabel);
            closeBtn.setContentDescription(closeLabel);
            closeBtn.setTextColor(textColor);
            closeBtn.setTextSize(android.util.TypedValue.COMPLEX_UNIT_SP, 13);
            closeBtn.setTypeface(android.graphics.Typeface.DEFAULT_BOLD);
            closeBtn.setGravity(android.view.Gravity.CENTER);
            closeBtn.setMinHeight(Math.round(36 * density));
            closeBtn.setMinWidth(Math.round(56 * density));
            closeBtn.setPadding(
                    Math.round(14 * density),
                    Math.round(8 * density),
                    Math.round(14 * density),
                    Math.round(8 * density));
            android.graphics.drawable.GradientDrawable closePill =
                    new android.graphics.drawable.GradientDrawable();
            closePill.setColor(isDark ? 0xFF2A2F3A : 0xFFE5E7EB);
            closePill.setCornerRadius(18 * density);
            closePill.setStroke(Math.max(1, Math.round(density)), borderColor);
            android.graphics.drawable.RippleDrawable closeBg =
                    new android.graphics.drawable.RippleDrawable(
                            android.content.res.ColorStateList.valueOf(
                                    isDark ? 0x33FFFFFF : 0x22000000),
                            closePill,
                            null);
            closeBtn.setBackground(closeBg);
            closeBtn.setClickable(true);
            closeBtn.setFocusable(true);
            closeBtn.setOnClickListener(v -> dialog.dismiss());
            header.addView(closeBtn);

            android.view.View divider = new android.view.View(this);
            divider.setBackgroundColor(borderColor);

            final android.webkit.WebView webView = new android.webkit.WebView(this);
            webView.setBackgroundColor(bgColor);
            android.webkit.WebSettings settings = webView.getSettings();
            settings.setJavaScriptEnabled(true);
            settings.setAllowFileAccess(false);
            settings.setAllowContentAccess(false);
            settings.setDomStorageEnabled(false);
            settings.setSupportMultipleWindows(false);
            settings.setJavaScriptCanOpenWindowsAutomatically(false);
            settings.setBlockNetworkLoads(!isMcpApp);

            final String themeMode = isDark ? "dark" : "light";
            webView.setWebViewClient(new android.webkit.WebViewClient() {
                @Override
                public boolean shouldOverrideUrlLoading(
                        android.webkit.WebView view, android.webkit.WebResourceRequest request) {
                    return true;
                }

                @Override
                public void onPageFinished(android.webkit.WebView view, String url) {
                    view.evaluateJavascript(
                            "window.vibex && window.vibex.setTheme('" + themeMode + "');",
                            null);
                }
            });

            webView.addJavascriptInterface(
                    new Object() {
                        @android.webkit.JavascriptInterface
                        public void postMessage(String messageJson) {
                            if (messageJson == null || messageJson.isEmpty()) {
                                return;
                            }
                            try {
                                org.json.JSONObject msg = new org.json.JSONObject(messageJson);
                                String msgType = msg.optString("type", "");
                                String targetSurface = msg.optString("surfaceId", surfaceId);
                                int targetRevision = msg.optInt("revision", revision);
                                if ("vibex:action".equals(msgType)) {
                                    String actionId = msg.optString("actionId", "");
                                    org.json.JSONObject payloadObj = msg.optJSONObject("payload");
                                    String valuesJson =
                                            payloadObj != null ? payloadObj.toString() : "{}";
                                    NativeHost.nativeHtmlSheetAction(
                                            targetSurface, targetRevision, actionId, valuesJson);
                                } else if ("vibex:mcp_request".equals(msgType)) {
                                    NativeHost.nativeHtmlSheetAction(
                                            targetSurface,
                                            targetRevision,
                                            "__vibex_mcp_request__",
                                            messageJson);
                                }
                            } catch (Exception ignored) {
                            }
                        }
                    },
                    "VibexAndroidBridge");

            root.addView(
                    header,
                    new android.widget.LinearLayout.LayoutParams(
                            android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                            android.view.ViewGroup.LayoutParams.WRAP_CONTENT));
            root.addView(
                    divider,
                    new android.widget.LinearLayout.LayoutParams(
                            android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                            Math.max(1, (int) density)));
            final android.widget.LinearLayout.LayoutParams webViewLp =
                    new android.widget.LinearLayout.LayoutParams(
                            android.view.ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f);
            root.addView(webView, webViewLp);

            final android.widget.FrameLayout hostContainer = new android.widget.FrameLayout(this);
            final int screenWidthDp = getResources().getConfiguration().screenWidthDp;
            final boolean isWideViewport = screenWidthDp >= HTML_SHEET_WIDE_BREAKPOINT_DP;
            if (isWideViewport) {
                hostContainer.setBackgroundColor(isDark ? 0x99000000 : 0x66000000);
                hostContainer.setOnClickListener(v -> dialog.dismiss());
                root.setClickable(true);
                int maxWidthPx = Math.round(HTML_SHEET_MAX_WIDTH_DP * density);
                int screenWidthPx = getResources().getDisplayMetrics().widthPixels;
                int cardWidth = Math.min(maxWidthPx, Math.max(1, screenWidthPx - Math.round(48 * density)));
                android.widget.FrameLayout.LayoutParams cardLp =
                        new android.widget.FrameLayout.LayoutParams(
                                cardWidth,
                                android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                                android.view.Gravity.CENTER_HORIZONTAL);
                hostContainer.addView(root, cardLp);
            } else {
                hostContainer.addView(
                        root,
                        new android.widget.FrameLayout.LayoutParams(
                                android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                                android.view.ViewGroup.LayoutParams.MATCH_PARENT));
            }

            final java.util.function.Consumer<HtmlSheetInsets> applyInsets = insets -> {
                int leftInset = isWideViewport ? 0 : insets.left;
                int rightInset = isWideViewport ? 0 : insets.right;
                int headerLeft = padH + leftInset;
                int headerTop = insets.top + padV;
                int headerRight = padH + rightInset;
                if (header.getPaddingLeft() != headerLeft
                        || header.getPaddingTop() != headerTop
                        || header.getPaddingRight() != headerRight
                        || header.getPaddingBottom() != padV) {
                    header.setPadding(headerLeft, headerTop, headerRight, padV);
                }
                if (webViewLp.leftMargin != leftInset || webViewLp.rightMargin != rightInset) {
                    webViewLp.leftMargin = leftInset;
                    webViewLp.rightMargin = rightInset;
                    webView.setLayoutParams(webViewLp);
                }
                if (root.getPaddingBottom() != insets.bottom) {
                    root.setPadding(0, 0, 0, insets.bottom);
                }
            };
            applyInsets.accept(resolveHtmlSheetInsets(null));
            androidx.core.view.ViewCompat.setOnApplyWindowInsetsListener(
                    hostContainer,
                    (v, windowInsets) -> {
                        applyInsets.accept(resolveHtmlSheetInsets(windowInsets));
                        return androidx.core.view.WindowInsetsCompat.CONSUMED;
                    });

            dialog.setContentView(hostContainer);
            configureHtmlSheetWindow(dialog, isDark);
            dialog.setOnDismissListener(d -> {
                if (htmlSheetDialog == dialog) {
                    htmlSheetDialog = null;
                    htmlSheetWebView = null;
                    htmlSheetSurfaceId = null;
                }
                webView.stopLoading();
                webView.removeJavascriptInterface("VibexAndroidBridge");
                webView.destroy();
            });
            webView.loadDataWithBaseURL(null, html, "text/html", "UTF-8", null);
            htmlSheetDialog = dialog;
            htmlSheetWebView = webView;
            htmlSheetSurfaceId = surfaceId;
            dialog.show();
            android.view.Window shownWindow = dialog.getWindow();
            if (shownWindow != null) {
                shownWindow.setLayout(
                        android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                        android.view.ViewGroup.LayoutParams.MATCH_PARENT);
            }
            androidx.core.view.ViewCompat.requestApplyInsets(hostContainer);
            hostContainer.post(() -> androidx.core.view.ViewCompat.requestApplyInsets(hostContainer));
        } catch (Exception ignored) {
        }
    }

    @SuppressWarnings("deprecation")
    private void configureHtmlSheetWindow(android.app.Dialog dialog, boolean isDark) {
        android.view.Window dialogWindow = dialog.getWindow();
        if (dialogWindow == null) {
            return;
        }
        dialogWindow.setLayout(
                android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                android.view.ViewGroup.LayoutParams.MATCH_PARENT);
        dialogWindow.setSoftInputMode(
                android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        androidx.core.view.WindowCompat.setDecorFitsSystemWindows(dialogWindow, false);
        dialogWindow.addFlags(
                android.view.WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS);
        dialogWindow.setStatusBarColor(android.graphics.Color.TRANSPARENT);
        dialogWindow.setNavigationBarColor(android.graphics.Color.TRANSPARENT);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q) {
            dialogWindow.setNavigationBarContrastEnforced(false);
        }
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.P) {
            android.view.WindowManager.LayoutParams attrs = dialogWindow.getAttributes();
            attrs.layoutInDisplayCutoutMode =
                    android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R
                            ? android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                            : android.view.WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            dialogWindow.setAttributes(attrs);
        }
        androidx.core.view.WindowInsetsControllerCompat controller =
                androidx.core.view.WindowCompat.getInsetsController(
                        dialogWindow, dialogWindow.getDecorView());
        if (controller != null) {
            controller.setAppearanceLightStatusBars(!isDark);
            controller.setAppearanceLightNavigationBars(!isDark);
        }
    }

    private HtmlSheetInsets resolveHtmlSheetInsets(
            androidx.core.view.WindowInsetsCompat dialogInsets) {
        int barMask =
                androidx.core.view.WindowInsetsCompat.Type.systemBars()
                        | androidx.core.view.WindowInsetsCompat.Type.displayCutout();
        androidx.core.graphics.Insets dBars =
                dialogInsets != null
                        ? dialogInsets.getInsets(barMask)
                        : androidx.core.graphics.Insets.NONE;
        androidx.core.graphics.Insets dIme =
                dialogInsets != null
                        ? dialogInsets.getInsets(
                                androidx.core.view.WindowInsetsCompat.Type.ime())
                        : androidx.core.graphics.Insets.NONE;

        androidx.core.view.WindowInsetsCompat hostInsets =
                getWindow() != null
                        ? androidx.core.view.ViewCompat.getRootWindowInsets(
                                getWindow().getDecorView())
                        : null;
        androidx.core.graphics.Insets hBars =
                hostInsets != null
                        ? hostInsets.getInsets(barMask)
                        : androidx.core.graphics.Insets.NONE;

        int fallbackStatusBar = 0;
        int resId = getResources().getIdentifier("status_bar_height", "dimen", "android");
        if (resId > 0) {
            fallbackStatusBar = getResources().getDimensionPixelSize(resId);
        }

        return HtmlSheetInsets.resolve(
                dBars.left,
                dBars.top,
                dBars.right,
                dBars.bottom,
                dIme.bottom,
                hostInsets != null,
                hBars.left,
                hBars.top,
                hBars.right,
                hBars.bottom,
                fallbackStatusBar);
    }

    private String tr(String en, String zhCn, String zhTw) {
        java.util.Locale locale = getResources().getConfiguration().getLocales().get(0);
        if (!"zh".equals(locale.getLanguage())) {
            return en;
        }
        String region = locale.getCountry();
        boolean traditional =
                "TW".equalsIgnoreCase(region)
                        || "HK".equalsIgnoreCase(region)
                        || "MO".equalsIgnoreCase(region);
        if (!traditional) {
            traditional = "Hant".equalsIgnoreCase(locale.getScript());
        }
        return traditional ? zhTw : zhCn;
    }

    private void deliverHtmlSheetBridgeReplies(String rawJson) {
        try {
            org.json.JSONArray replies = new org.json.JSONArray(rawJson);
            for (int i = 0; i < replies.length(); i++) {
                org.json.JSONObject reply = replies.optJSONObject(i);
                if (reply == null) {
                    continue;
                }
                String targetSurface = reply.optString("surfaceId", "");
                String requestId = reply.optString("requestId", "");
                String responseJson = reply.optString("responseJson", "{}");
                String openUrl = reply.optString("openUrl", "").trim();

                if (htmlSheetWebView != null
                        && !requestId.isEmpty()
                        && (targetSurface.isEmpty()
                                || targetSurface.equals(htmlSheetSurfaceId))) {
                    String quotedId = org.json.JSONObject.quote(requestId);
                    String js =
                            "window.__vibexResolveBridge && window.__vibexResolveBridge("
                                    + quotedId
                                    + ", "
                                    + responseJson
                                    + ");";
                    htmlSheetWebView.evaluateJavascript(js, null);
                }

                if (!openUrl.isEmpty()) {
                    try {
                        Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(openUrl));
                        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                        startActivity(intent);
                    } catch (Exception ignored) {
                    }
                }
            }
        } catch (Exception ignored) {
        }
    }

    private void downloadUpdate(String url) {
        try {
            File directory = new File(getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), "updates");
            if (!directory.exists() && !directory.mkdirs()) {
                return;
            }
            File apk = new File(directory, "vibex-update.apk");
            updateApkPath = apk.getAbsolutePath();
            DownloadManager.Request request = new DownloadManager.Request(Uri.parse(url));
            request.setTitle("Vibex update");
            request.setMimeType("application/vnd.android.package-archive");
            request.setDestinationUri(Uri.fromFile(apk));
            request.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED);
            DownloadManager manager = (DownloadManager) getSystemService(Context.DOWNLOAD_SERVICE);
            updateDownloadId = manager.enqueue(request);
        } catch (Exception error) {
            updateDownloadId = -1;
            updateApkPath = null;
        }
    }

    private void installApk(String path) {
        try {
            File apk = new File(path);
            Uri uri = FileProvider.getUriForFile(this, getPackageName() + ".files", apk);
            Intent intent = new Intent(Intent.ACTION_VIEW);
            intent.setDataAndType(uri, "application/vnd.android.package-archive");
            intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
            startActivity(intent);
        } catch (Exception error) {
            // The user can still install from the release page.
        }
    }

    private void openCamera() {
        // The app declares CAMERA, and Android refuses the capture intent to
        // an app that declares it without holding it. Ask first; the capture
        // is started from the answer.
        if (checkSelfPermission(android.Manifest.permission.CAMERA)
                != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            requestPermissions(
                    new String[] {android.Manifest.permission.CAMERA},
                    CAMERA_PERMISSION_REQUEST);
            return;
        }
        startCapture();
    }

    private void startCapture() {
        try {
            File directory = new File(getCacheDir(), "camera");
            if (!directory.exists() && !directory.mkdirs()) {
                NativeHost.nativeCameraFailed("the camera directory could not be made");
                return;
            }
            File photo = new File(directory, "shot-" + System.currentTimeMillis() + ".jpg");
            cameraPath = photo.getAbsolutePath();
            Uri uri = FileProvider.getUriForFile(this, getPackageName() + ".files", photo);
            Intent intent = new Intent(MediaStore.ACTION_IMAGE_CAPTURE);
            intent.putExtra(MediaStore.EXTRA_OUTPUT, uri);
            intent.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            // A phone with no camera app is a phone with nothing to resolve
            // this intent; without the check startActivityForResult throws and
            // the app looked as if the button did nothing.
            if (intent.resolveActivity(getPackageManager()) == null) {
                cameraPath = null;
                NativeHost.nativeCameraFailed("no camera app is installed");
                return;
            }
            startActivityForResult(intent, CAMERA_REQUEST);
        } catch (Exception error) {
            cameraPath = null;
            NativeHost.nativeCameraFailed(
                    error.getMessage() == null ? error.toString() : error.getMessage());
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == CAMERA_REQUEST) {
            if (resultCode == RESULT_OK && cameraPath != null) {
                NativeHost.nativeCameraPhoto(cameraPath);
            } else if (resultCode != RESULT_CANCELED) {
                // A cancelled capture is the reader changing their mind and
                // says nothing; a failed one would otherwise be silent.
                NativeHost.nativeCameraFailed("the camera returned no photo");
            }
            cameraPath = null;
            return;
        }
        if (requestCode != SCAN_REQUEST) {
            return;
        }
        scanning = false;
        if (resultCode == RESULT_OK && data != null) {
            String value = data.getStringExtra(ScannerActivity.EXTRA_RESULT);
            if (value != null) {
                NativeHost.nativeScanResult(value);
            }
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(requestCode, permissions, results);
        if (requestCode == CAMERA_PERMISSION_REQUEST) {
            if (results.length > 0
                    && results[0] == android.content.pm.PackageManager.PERMISSION_GRANTED) {
                startCapture();
            } else {
                NativeHost.nativeCameraFailed("camera access was refused");
            }
            return;
        }
        if (requestCode == NOTIFICATION_PERMISSION_REQUEST) {
            ai.vibex.mobile.live.LiveActivityPlatform.reportSystemStatus(this);
            return;
        }
        if (requestCode == ai.vibex.mobile.VoiceInputController.AUDIO_PERMISSION_REQUEST) {
            boolean granted = results.length > 0
                    && results[0] == android.content.pm.PackageManager.PERMISSION_GRANTED;
            if (voiceInput != null) {
                voiceInput.onPermissionResult(granted);
            }
            return;
        }
        lanDiscovery.onRequestPermissionsResult(requestCode, results);
    }

    /**
     * Phones stay locked to portrait while tablets, unfolded foldables
     * ({@code smallestScreenWidthDp >= 600}), and multi-window sessions rotate freely.
     */
    private void syncOrientationForScreenSize(android.content.res.Configuration config) {
        boolean isLargeScreen = config != null
                && config.smallestScreenWidthDp
                        != android.content.res.Configuration.SMALLEST_SCREEN_WIDTH_DP_UNDEFINED
                && config.smallestScreenWidthDp >= TABLET_MIN_SMALLEST_WIDTH_DP;
        int desired = (isLargeScreen || isInMultiWindowMode())
                ? android.content.pm.ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
                : android.content.pm.ActivityInfo.SCREEN_ORIENTATION_PORTRAIT;
        if (getRequestedOrientation() != desired) {
            setRequestedOrientation(desired);
        }
    }

    @Override
    public void onConfigurationChanged(android.content.res.Configuration config) {
        super.onConfigurationChanged(config);
        syncOrientationForScreenSize(config);
        DevActivity.systemBars(this);
        ai.vibex.mobile.live.LiveActivityController.onConfigurationChanged();
        // A change the running activity does take (the window resized, the
        // appearance switched): the bars are this activity's to redraw, and
        // the view has to apply them again.
        if (view != null) {
            view.mounter().applySystemBars();
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (view != null) {
            view.handleUrlSchemeIntent(intent);
        }
        readSharedText(intent);
        readShortcut(intent);
        readLiveActivityIntent(intent);
    }

    private void readLiveActivityIntent(Intent intent) {
        if (intent == null) {
            return;
        }
        String sessionId = intent.getStringExtra(
                ai.vibex.mobile.live.LiveActivityController.EXTRA_OPEN_SESSION_ID);
        if (sessionId != null && !sessionId.trim().isEmpty()) {
            ai.vibex.mobile.live.AgentNotificationController.cancelForSession(sessionId);
            NativeHost.nativeLiveActivityOpenSession(sessionId);
        }
    }

    private void openAppSettings() {
        Intent intent = new Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS);
        intent.setData(android.net.Uri.fromParts("package", getPackageName(), null));
        startActivity(intent);
    }

    private void readShortcut(Intent intent) {
        // The action ships as the GPUI client's: a shortcut the launcher saved
        // before the upgrade still fires after it, and the string is the app's
        // identity, not this package's.
        if (intent != null
                && "ai.vibex.mobile.NEW_SESSION".equals(intent.getAction())) {
            NativeHost.nativeNewSession();
        }
    }

    private void readSharedText(Intent intent) {
        ai.vibex.mobile.ShareIntakeHelper.handleIntent(this, intent);
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (view == null || !view.handleBack()) {
            super.onBackPressed();
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        ConnectionService.ensureRunningIfDesired(this);
        NativeHost.nativeConnectionWake();
        ai.vibex.mobile.live.LiveActivityPlatform.reportSystemStatus(this);
        ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.attachActivity(this);
        ai.vibex.mobile.vscreen.core.PhoneRpcDispatcher.onActivityResumed();
    }

    @Override
    protected void onDestroy() {
        handler.removeCallbacks(poll);
        unregisterNetworkCallback();
        if (updateReceiver != null) {
            unregisterReceiver(updateReceiver);
            updateReceiver = null;
        }
        if (lanDiscovery != null) {
            lanDiscovery.stop();
        }
        if (voiceInput != null) {
            voiceInput.destroy();
            voiceInput = null;
        }
        if (htmlSheetDialog != null) {
            htmlSheetDialog.dismiss();
            htmlSheetDialog = null;
        }
        // The activity goes, the app does not: the system is making this one
        // again for a configuration change, and `onCreate` will take the view
        // over. Only a real exit destroys it and dismisses the connection
        // service notification.
        if (isChangingConfigurations() && view != null && view.canMove()) {
            view.leaveActivity();
        } else {
            ai.vibex.mobile.live.LiveActivityController.cancel();
            ConnectionService.stop(this);
            if (view != null) {
                view.destroy();
            }
        }
        super.onDestroy();
    }

    /**
     * What the activity made again for a configuration change takes over: the
     * running app, not a new one.
     *
     * The view is kept only when it can move ({@link NshView#canMove}), which
     * needs the {@link android.content.MutableContextWrapper} `onCreate` gives
     * it; otherwise the system gets `null` and starts the app over, as before.
     */
    @Override
    public Object onRetainNonConfigurationInstance() {
        return view != null && view.canMove() ? new Kept(view) : null;
    }

    /** The running app, handed to the activity the system makes next. */
    private static final class Kept {
        final NshView view;

        Kept(NshView view) {
            this.view = view;
        }
    }
}
