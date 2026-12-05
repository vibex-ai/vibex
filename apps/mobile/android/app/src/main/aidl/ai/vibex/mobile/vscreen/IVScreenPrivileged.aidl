package ai.vibex.mobile.vscreen;

import android.os.ParcelFileDescriptor;
import android.view.Surface;

interface IVScreenPrivileged {
    void destroy();
    int createOrAttachDisplay(in Surface surface, int width, int height, int dpi);
    void parkDisplay();
    void destroyDisplay();
    int getDisplayId();
    String getDisplayMetaJson();
    String launchAppOnDisplayJson(String packageName, int userId, boolean muteAudio);
    boolean injectTap(long expectedEpoch, float x, float y, int durationMs);
    boolean injectSwipe(long expectedEpoch, float x1, float y1, float x2, float y2, int durationMs);
    boolean injectTouchEvent(long expectedEpoch, int action, float x, float y, long downTime, long eventTime);
    boolean injectKey(long expectedEpoch, int keyCode);
    boolean injectTextViaClipboard(long expectedEpoch, String text);
    long getEpoch();
    long fenceAndCancel(String reason);
    String restoreAllMutedAudioJson();
    String getMainTopAppJson();
    String listUserProfilesJson();
    String moveTopTaskToMainJson();
    String movePackageToVirtualDisplayJson(String packageName, int userId, boolean muteAudio);
    boolean captureMainDisplayToFd(in ParcelFileDescriptor outFd);
}
