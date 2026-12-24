package com.longbridge.nsh;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.drawable.GradientDrawable;
import android.hardware.Camera;
import android.net.Uri;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.GestureDetector;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.ScaleGestureDetector;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import com.google.zxing.BarcodeFormat;
import com.google.zxing.BinaryBitmap;
import com.google.zxing.DecodeHintType;
import com.google.zxing.LuminanceSource;
import com.google.zxing.MultiFormatReader;
import com.google.zxing.RGBLuminanceSource;
import com.google.zxing.Result;
import com.google.zxing.common.GlobalHistogramBinarizer;
import com.google.zxing.common.HybridBinarizer;
import com.journeyapps.barcodescanner.BarcodeCallback;
import com.journeyapps.barcodescanner.BarcodeResult;
import com.journeyapps.barcodescanner.BarcodeView;
import com.journeyapps.barcodescanner.CameraPreview;
import com.journeyapps.barcodescanner.Decoder;
import com.journeyapps.barcodescanner.DecoderFactory;
import com.journeyapps.barcodescanner.camera.CameraSettings;

import java.io.InputStream;
import java.util.Collections;
import java.util.EnumMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;

/**
 * The pairing scanner, matching the iOS client's: full-screen camera,
 * viewfinder guide, close, zoom toggle, tap-to-focus, pinch-to-zoom, a hint,
 * and a gallery fallback for when the code is already a screenshot or the
 * camera is unavailable.
 *
 * <p>Decodes across the full preview frame with continuous autofocus,
 * {@code TRY_HARDER}, and dual binarizers so dense desktop QR codes lock on
 * without requiring an exact phone distance or position.
 *
 * <p>Only a {@code vibex://} pairing entry is returned; any other QR keeps the
 * scanner open so the person can try again, and a picked image without one
 * says so without closing.
 */
@SuppressWarnings("deprecation")
public final class ScannerActivity extends Activity {
    static final String EXTRA_RESULT = "com.longbridge.nsh.SCANNER_RESULT";

    private static final int CAMERA_REQUEST = 101;
    private static final int PICK_IMAGE_REQUEST = 102;
    private static final long INVALID_TOAST_INTERVAL_MS = 2500L;
    private static final float MAX_ZOOM_RATIO = 4.0f;
    private static final int PICKED_MAX_DIMENSION = 2048;
    private static final int TABLET_MIN_SMALLEST_WIDTH_DP = 600;

    private BarcodeView camera;
    private ViewfinderOverlay overlay;
    private TextView zoomToggle;
    private boolean finished;
    private long lastInvalidToastAtMs;

    private boolean zoomSupported;
    private int maxZoomIndex;
    private List<Integer> zoomRatios = Collections.emptyList();
    private float currentZoomRatio = 1.0f;
    private float maxZoomRatio = 1.0f;
    private int currentZoomIndex;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        syncOrientationForScreenSize(getResources().getConfiguration());

        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);

        camera = new BarcodeView(this);
        CameraSettings settings = camera.getCameraSettings();
        settings.setAutoFocusEnabled(true);
        settings.setContinuousFocusEnabled(true);
        settings.setMeteringEnabled(true);
        settings.setExposureEnabled(true);
        camera.setCameraSettings(settings);
        // Decode across the full visible frame so the QR code does not have to
        // sit inside a rigid center crop rectangle.
        camera.setMarginFraction(0.0);
        camera.setDecoderFactory(new QrDecoderFactory());
        camera.addStateListener(new CameraPreview.StateListener() {
            @Override
            public void previewSized() {}

            @Override
            public void previewStarted() {
                configureZoomCapabilities();
            }

            @Override
            public void previewStopped() {}

            @Override
            public void cameraError(Exception error) {}

            @Override
            public void cameraClosed() {}
        });
        camera.decodeContinuous(new BarcodeCallback() {
            @Override
            public void barcodeResult(BarcodeResult result) {
                onCode(result.getText());
            }

            @Override
            public void possibleResultPoints(List<com.google.zxing.ResultPoint> points) {}
        });
        root.addView(camera, matchParent());

        overlay = new ViewfinderOverlay(this);
        root.addView(overlay, matchParent());

        installCameraGestures();

        ImageButton close = new ImageButton(this);
        close.setImageResource(android.R.drawable.ic_menu_close_clear_cancel);
        close.setColorFilter(Color.WHITE);
        close.setBackgroundColor(Color.TRANSPARENT);
        close.setContentDescription(tr("Close scanner", "关闭扫码", "關閉掃描"));
        close.setOnClickListener(view -> finish());
        FrameLayout.LayoutParams closeParams = new FrameLayout.LayoutParams(dp(48), dp(48));
        closeParams.gravity = Gravity.TOP | Gravity.END;
        closeParams.topMargin = dp(16);
        closeParams.rightMargin = dp(12);
        root.addView(close, closeParams);

        LinearLayout footer = new LinearLayout(this);
        footer.setOrientation(LinearLayout.VERTICAL);
        footer.setGravity(Gravity.CENTER_HORIZONTAL);

        zoomToggle = buildPillButton("1×");
        zoomToggle.setVisibility(View.GONE);
        zoomToggle.setOnClickListener(view -> toggleZoomPreset());
        LinearLayout.LayoutParams zoomParams = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        zoomParams.bottomMargin = dp(14);
        footer.addView(zoomToggle, zoomParams);

        TextView hint = new TextView(this);
        hint.setText(tr(
                "Scan the pairing QR code shown by Vibex, or pick a screenshot",
                "扫描 Vibex 显示的配对二维码，或选择一张截图",
                "掃描 Vibex 顯示的配對 QR Code，或選擇一張截圖"));
        hint.setTextColor(0xEEFFFFFF);
        hint.setTextSize(15);
        hint.setGravity(Gravity.CENTER);
        footer.addView(hint);

        TextView pick = buildPillButton(tr("Choose from photos", "从相册选择", "從相簿選擇"));
        pick.setOnClickListener(view -> pickPhoto());
        LinearLayout.LayoutParams pickParams = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        pickParams.topMargin = dp(16);
        footer.addView(pick, pickParams);

        FrameLayout.LayoutParams footerParams = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        footerParams.gravity = Gravity.BOTTOM;
        footerParams.leftMargin = dp(24);
        footerParams.rightMargin = dp(24);
        footerParams.bottomMargin = dp(56);
        root.addView(footer, footerParams);

        setContentView(root);

        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            camera.resume();
        } else {
            requestPermissions(new String[] {Manifest.permission.CAMERA}, CAMERA_REQUEST);
        }
    }

    private TextView buildPillButton(String label) {
        TextView button = new TextView(this);
        button.setText(label);
        button.setTextColor(Color.WHITE);
        button.setTextSize(15);
        button.setGravity(Gravity.CENTER);
        button.setPadding(dp(24), dp(12), dp(24), dp(12));
        GradientDrawable pill = new GradientDrawable();
        pill.setColor(0x33FFFFFF);
        pill.setCornerRadius(dp(24));
        pill.setStroke(dp(1), 0x66FFFFFF);
        button.setBackground(pill);
        button.setClickable(true);
        button.setFocusable(true);
        return button;
    }

    private void installCameraGestures() {
        ScaleGestureDetector scaleDetector = new ScaleGestureDetector(
                this,
                new ScaleGestureDetector.SimpleOnScaleGestureListener() {
                    @Override
                    public boolean onScale(ScaleGestureDetector detector) {
                        if (!zoomSupported || maxZoomRatio <= 1.0f) {
                            return false;
                        }
                        float nextRatio = Math.max(
                                1.0f,
                                Math.min(maxZoomRatio, currentZoomRatio * detector.getScaleFactor()));
                        applyZoomRatio(nextRatio);
                        return true;
                    }
                });
        GestureDetector tapDetector = new GestureDetector(
                this,
                new GestureDetector.SimpleOnGestureListener() {
                    @Override
                    public boolean onSingleTapConfirmed(MotionEvent event) {
                        focusAtPoint(event.getX(), event.getY());
                        return true;
                    }

                    @Override
                    public boolean onDoubleTap(MotionEvent event) {
                        toggleZoomPreset();
                        return true;
                    }
                });
        overlay.setOnTouchListener((view, event) -> {
            scaleDetector.onTouchEvent(event);
            if (!scaleDetector.isInProgress()) {
                tapDetector.onTouchEvent(event);
            }
            return true;
        });
    }

    private void configureZoomCapabilities() {
        camera.changeCameraParameters(params -> {
            if (params == null || !params.isZoomSupported()) {
                return params;
            }
            int maxIndex = params.getMaxZoom();
            List<Integer> ratios = params.getZoomRatios();
            if (maxIndex <= 0 || ratios == null || ratios.isEmpty()) {
                return params;
            }
            int cappedMaxIndex = Math.min(maxIndex, ratios.size() - 1);
            float maxRatio = Math.min(MAX_ZOOM_RATIO, ratios.get(cappedMaxIndex) / 100.0f);
            int targetIndex = zoomIndexForRatio(ratios, cappedMaxIndex, currentZoomRatio);
            if (targetIndex != params.getZoom()) {
                params.setZoom(targetIndex);
            }
            int appliedRatioHundredths = ratios.get(targetIndex);
            runOnUiThread(() -> {
                zoomSupported = maxRatio >= 1.5f;
                maxZoomIndex = cappedMaxIndex;
                zoomRatios = ratios;
                maxZoomRatio = maxRatio;
                currentZoomIndex = targetIndex;
                currentZoomRatio = Math.max(1.0f, appliedRatioHundredths / 100.0f);
                updateZoomToggleLabel();
            });
            return params;
        });
    }

    private void toggleZoomPreset() {
        if (!zoomSupported || maxZoomRatio < 1.5f) {
            return;
        }
        float target = currentZoomRatio < 1.5f ? Math.min(2.0f, maxZoomRatio) : 1.0f;
        applyZoomRatio(target);
    }

    private void applyZoomRatio(float targetRatio) {
        if (!zoomSupported || zoomRatios.isEmpty()) {
            return;
        }
        float clamped = Math.max(1.0f, Math.min(maxZoomRatio, targetRatio));
        currentZoomRatio = clamped;
        int targetIndex = zoomIndexForRatio(zoomRatios, maxZoomIndex, clamped);
        if (targetIndex == currentZoomIndex) {
            return;
        }
        currentZoomIndex = targetIndex;
        updateZoomToggleLabel();
        camera.changeCameraParameters(params -> {
            if (params != null && params.isZoomSupported()) {
                params.setZoom(Math.min(targetIndex, params.getMaxZoom()));
            }
            return params;
        });
    }

    private static int zoomIndexForRatio(List<Integer> ratios, int maxIndex, float targetRatio) {
        int targetHundredths = Math.round(targetRatio * 100.0f);
        int bestIndex = 0;
        int bestDiff = Integer.MAX_VALUE;
        int limit = Math.min(maxIndex, ratios.size() - 1);
        for (int i = 0; i <= limit; i++) {
            int diff = Math.abs(ratios.get(i) - targetHundredths);
            if (diff < bestDiff) {
                bestDiff = diff;
                bestIndex = i;
            }
        }
        return bestIndex;
    }

    private void updateZoomToggleLabel() {
        if (!zoomSupported || zoomRatios.isEmpty()) {
            zoomToggle.setVisibility(View.GONE);
            return;
        }
        zoomToggle.setVisibility(View.VISIBLE);
        int index = Math.max(0, Math.min(currentZoomIndex, zoomRatios.size() - 1));
        float appliedRatio = Math.max(1.0f, zoomRatios.get(index) / 100.0f);
        if (Math.abs(appliedRatio - Math.round(appliedRatio)) < 0.08f) {
            zoomToggle.setText(String.format(Locale.US, "%d×", Math.round(appliedRatio)));
        } else {
            zoomToggle.setText(String.format(Locale.US, "%.1f×", appliedRatio));
        }
    }

    private void focusAtPoint(float x, float y) {
        int width = overlay.getWidth();
        int height = overlay.getHeight();
        if (width <= 0 || height <= 0) {
            return;
        }
        overlay.showFocusIndicator(x, y);
        // Map the view coordinate into Android's [-1000, 1000] camera sensor space
        // according to the active preview rotation (portrait phones rotate 90°,
        // while tablets and unfolded foldables can scan in any orientation).
        float nx = x / width;
        float ny = y / height;
        float sensorU;
        float sensorV;
        switch (resolveCameraDisplayRotation()) {
            case 0:
                sensorU = nx;
                sensorV = ny;
                break;
            case 180:
                sensorU = 1.0f - nx;
                sensorV = 1.0f - ny;
                break;
            case 270:
                sensorU = 1.0f - ny;
                sensorV = nx;
                break;
            case 90:
            default:
                sensorU = ny;
                sensorV = 1.0f - nx;
                break;
        }
        int sensorX = clampCameraCoord(Math.round(sensorU * 2000.0f - 1000.0f));
        int sensorY = clampCameraCoord(Math.round(sensorV * 2000.0f - 1000.0f));
        int half = 120;
        Rect areaRect = new Rect(
                clampCameraCoord(sensorX - half),
                clampCameraCoord(sensorY - half),
                clampCameraCoord(sensorX + half),
                clampCameraCoord(sensorY + half));
        List<Camera.Area> areas = Collections.singletonList(new Camera.Area(areaRect, 1000));
        camera.changeCameraParameters(params -> {
            if (params == null) {
                return null;
            }
            if (params.getMaxNumFocusAreas() > 0) {
                params.setFocusAreas(areas);
            }
            if (params.getMaxNumMeteringAreas() > 0) {
                params.setMeteringAreas(areas);
            }
            List<String> focusModes = params.getSupportedFocusModes();
            if (focusModes != null && focusModes.contains(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE)) {
                params.setFocusMode(Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE);
            }
            return params;
        });
    }

    private int resolveCameraDisplayRotation() {
        int sensorOrientation = 90;
        try {
            Camera.CameraInfo info = new Camera.CameraInfo();
            int count = Camera.getNumberOfCameras();
            for (int i = 0; i < count; i++) {
                Camera.getCameraInfo(i, info);
                if (info.facing == Camera.CameraInfo.CAMERA_FACING_BACK) {
                    sensorOrientation = info.orientation;
                    break;
                }
            }
        } catch (Exception ignored) {
        }
        int surfaceRotation = android.view.Surface.ROTATION_0;
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R
                && getDisplay() != null) {
            surfaceRotation = getDisplay().getRotation();
        } else if (getWindowManager() != null && getWindowManager().getDefaultDisplay() != null) {
            surfaceRotation = getWindowManager().getDefaultDisplay().getRotation();
        }
        int displayDegrees;
        switch (surfaceRotation) {
            case android.view.Surface.ROTATION_90:
                displayDegrees = 90;
                break;
            case android.view.Surface.ROTATION_180:
                displayDegrees = 180;
                break;
            case android.view.Surface.ROTATION_270:
                displayDegrees = 270;
                break;
            case android.view.Surface.ROTATION_0:
            default:
                displayDegrees = 0;
                break;
        }
        return (sensorOrientation - displayDegrees + 360) % 360;
    }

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
        if (overlay != null) {
            overlay.invalidate();
        }
        if (camera != null
                && checkSelfPermission(Manifest.permission.CAMERA)
                        == PackageManager.PERMISSION_GRANTED) {
            camera.pause();
            camera.resume();
        }
    }

    private static int clampCameraCoord(int value) {
        return Math.max(-1000, Math.min(1000, value));
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(requestCode, permissions, results);
        if (requestCode != CAMERA_REQUEST) {
            return;
        }
        if (results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED) {
            camera.resume();
        } else {
            Toast.makeText(
                            this,
                            tr(
                                    "Camera access is off. Pick a screenshot instead",
                                    "没有相机权限，请改用从相册选择",
                                    "沒有相機權限，請改從相簿選擇"),
                            Toast.LENGTH_LONG)
                    .show();
        }
    }

    private void onCode(String value) {
        if (finished || value == null) {
            return;
        }
        if (!isPairingEntry(value)) {
            long now = SystemClock.elapsedRealtime();
            if (now - lastInvalidToastAtMs >= INVALID_TOAST_INTERVAL_MS) {
                lastInvalidToastAtMs = now;
                Toast.makeText(
                                this,
                                tr(
                                        "That is not a Vibex pairing code",
                                        "这不是 Vibex 配对码",
                                        "這不是 Vibex 配對碼"),
                                Toast.LENGTH_SHORT)
                        .show();
            }
            return;
        }
        finished = true;
        overlay.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
        camera.pause();
        Intent data = new Intent();
        data.putExtra(EXTRA_RESULT, value);
        setResult(RESULT_OK, data);
        camera.postDelayed(this::finish, 200);
    }

    private static boolean isPairingEntry(String value) {
        return value.startsWith("vibex://open/")
                || value.startsWith("vibex://pair#")
                || (value.startsWith("vibex://") && value.contains("#/pair/"));
    }

    private void pickPhoto() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("image/*");
        try {
            startActivityForResult(intent, PICK_IMAGE_REQUEST);
        } catch (android.content.ActivityNotFoundException error) {
            Toast.makeText(
                            this,
                            tr(
                                    "No photo picker is available on this device",
                                    "此设备上没有可用的图片选择器",
                                    "此裝置上沒有可用的圖片選擇器"),
                            Toast.LENGTH_LONG)
                    .show();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != PICK_IMAGE_REQUEST || resultCode != RESULT_OK || data == null) {
            return;
        }
        Uri uri = data.getData();
        if (uri != null) {
            decodePicked(uri);
        }
    }

    /** Decodes a pairing entry out of an image the person picked. */
    private void decodePicked(Uri uri) {
        String value = null;
        try {
            Bitmap bitmap = decodeBoundedBitmap(uri);
            if (bitmap != null) {
                try {
                    value = decodeQrBitmap(bitmap);
                } finally {
                    bitmap.recycle();
                }
            }
        } catch (Exception ignored) {
            // A missing or unreadable image is the same as no code.
        }
        if (value != null && isPairingEntry(value)) {
            onCode(value);
        } else {
            Toast.makeText(
                            this,
                            tr(
                                    "No Vibex pairing code in that image",
                                    "这张图片里没有 Vibex 配对码",
                                    "這張圖片裡沒有 Vibex 配對碼"),
                            Toast.LENGTH_LONG)
                    .show();
        }
    }

    private Bitmap decodeBoundedBitmap(Uri uri) throws Exception {
        BitmapFactory.Options bounds = new BitmapFactory.Options();
        bounds.inJustDecodeBounds = true;
        try (InputStream input = getContentResolver().openInputStream(uri)) {
            BitmapFactory.decodeStream(input, null, bounds);
        }
        int sampleSize = 1;
        int longest = Math.max(bounds.outWidth, bounds.outHeight);
        while (longest / sampleSize > PICKED_MAX_DIMENSION) {
            sampleSize *= 2;
        }
        BitmapFactory.Options decodeOptions = new BitmapFactory.Options();
        decodeOptions.inSampleSize = sampleSize;
        try (InputStream input = getContentResolver().openInputStream(uri)) {
            return BitmapFactory.decodeStream(input, null, decodeOptions);
        }
    }

    private static String decodeQrBitmap(Bitmap bitmap) {
        int width = bitmap.getWidth();
        int height = bitmap.getHeight();
        int[] pixels = new int[width * height];
        bitmap.getPixels(pixels, 0, width, 0, 0, width, height);
        RGBLuminanceSource source = new RGBLuminanceSource(width, height, pixels);
        MultiFormatReader reader = new MultiFormatReader();
        reader.setHints(qrDecodeHints(null));
        try {
            return reader.decodeWithState(new BinaryBitmap(new HybridBinarizer(source))).getText();
        } catch (Exception ignored) {
            reader.reset();
        }
        try {
            return reader.decodeWithState(new BinaryBitmap(new GlobalHistogramBinarizer(source)))
                    .getText();
        } catch (Exception ignored) {
            return null;
        } finally {
            reader.reset();
        }
    }

    private static Map<DecodeHintType, Object> qrDecodeHints(Map<DecodeHintType, ?> baseHints) {
        Map<DecodeHintType, Object> hints = new EnumMap<>(DecodeHintType.class);
        if (baseHints != null) {
            hints.putAll(baseHints);
        }
        hints.put(DecodeHintType.POSSIBLE_FORMATS, Collections.singletonList(BarcodeFormat.QR_CODE));
        hints.put(DecodeHintType.TRY_HARDER, Boolean.TRUE);
        hints.put(DecodeHintType.CHARACTER_SET, "UTF-8");
        return hints;
    }

    @Override
    public void onBackPressed() {
        finish();
    }

    @Override
    protected void onPause() {
        camera.pause();
        super.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            camera.resume();
        }
    }

    @Override
    protected void onDestroy() {
        camera.pause();
        super.onDestroy();
    }

    private String tr(String en, String zhCn, String zhTw) {
        Locale locale = getResources().getConfiguration().getLocales().get(0);
        if (!"zh".equals(locale.getLanguage())) {
            return en;
        }
        String region = locale.getCountry();
        boolean traditional = "TW".equalsIgnoreCase(region)
                || "HK".equalsIgnoreCase(region)
                || "MO".equalsIgnoreCase(region);
        if (!traditional) {
            traditional = "Hant".equalsIgnoreCase(locale.getScript());
        }
        return traditional ? zhTw : zhCn;
    }

    private FrameLayout.LayoutParams matchParent() {
        return new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT);
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private static final class QrDecoderFactory implements DecoderFactory {
        @Override
        public Decoder createDecoder(Map<DecodeHintType, ?> baseHints) {
            MultiFormatReader reader = new MultiFormatReader();
            reader.setHints(qrDecodeHints(baseHints));
            return new QrDecoder(reader);
        }
    }

    private static final class QrDecoder extends Decoder {
        QrDecoder(MultiFormatReader reader) {
            super(reader);
        }

        @Override
        public Result decode(LuminanceSource source) {
            Result result = decode(new BinaryBitmap(new HybridBinarizer(source)));
            if (result != null) {
                return result;
            }
            return decode(new BinaryBitmap(new GlobalHistogramBinarizer(source)));
        }
    }

    /** The scrim, corner brackets, and tap-to-focus ring around the scan area. */
    private static final class ViewfinderOverlay extends View {
        private final Paint scrim = new Paint();
        private final Paint corners = new Paint();
        private final Paint focusRing = new Paint(Paint.ANTI_ALIAS_FLAG);
        private float focusX = -1f;
        private float focusY = -1f;
        private final Runnable clearFocus = () -> {
            focusX = -1f;
            focusY = -1f;
            invalidate();
        };

        ViewfinderOverlay(android.content.Context context) {
            super(context);
            float density = context.getResources().getDisplayMetrics().density;
            scrim.setColor(0x66000000);
            corners.setColor(Color.WHITE);
            corners.setStyle(Paint.Style.STROKE);
            corners.setStrokeWidth(4 * density);
            corners.setStrokeCap(Paint.Cap.SQUARE);
            focusRing.setColor(0xCCFFFFFF);
            focusRing.setStyle(Paint.Style.STROKE);
            focusRing.setStrokeWidth(2 * density);
        }

        void showFocusIndicator(float x, float y) {
            removeCallbacks(clearFocus);
            focusX = x;
            focusY = y;
            invalidate();
            postDelayed(clearFocus, 650);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            float density = getResources().getDisplayMetrics().density;
            float minDim = Math.min(getWidth(), getHeight());
            float side = Math.max(120 * density, Math.min(280 * density, minDim - 48 * density));
            float left = (getWidth() - side) / 2;
            float top = (getHeight() - side) * 0.42f;
            float right = left + side;
            float bottom = top + side;

            canvas.drawRect(0, 0, getWidth(), top, scrim);
            canvas.drawRect(0, bottom, getWidth(), getHeight(), scrim);
            canvas.drawRect(0, top, left, bottom, scrim);
            canvas.drawRect(right, top, getWidth(), bottom, scrim);

            float arm = 28 * density;
            canvas.drawLine(left, top, left + arm, top, corners);
            canvas.drawLine(left, top, left, top + arm, corners);
            canvas.drawLine(right, top, right - arm, top, corners);
            canvas.drawLine(right, top, right, top + arm, corners);
            canvas.drawLine(left, bottom, left + arm, bottom, corners);
            canvas.drawLine(left, bottom, left, bottom - arm, corners);
            canvas.drawLine(right, bottom, right - arm, bottom, corners);
            canvas.drawLine(right, bottom, right, bottom - arm, corners);

            if (focusX >= 0f && focusY >= 0f) {
                canvas.drawCircle(focusX, focusY, 26 * density, focusRing);
            }
        }
    }
}
