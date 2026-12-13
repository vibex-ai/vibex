package com.longbridge.nsh;

/**
 * Resolved edge-to-edge safe-area insets (in pixels) for the fullscreen
 * sandboxed HTML sheet dialog.
 */
final class HtmlSheetInsets {
    final int left;
    final int top;
    final int right;
    final int bottom;

    HtmlSheetInsets(int left, int top, int right, int bottom) {
        this.left = Math.max(0, left);
        this.top = Math.max(0, top);
        this.right = Math.max(0, right);
        this.bottom = Math.max(0, bottom);
    }

    /**
     * Merges live dialog system-bar/cutout insets with IME bottom inset and
     * host/resource fallbacks so the header never overlaps the status bar or
     * display cutout even on ROMs that report zero top insets to Dialog windows.
     */
    static HtmlSheetInsets resolve(
            int dialogLeft,
            int dialogTop,
            int dialogRight,
            int dialogBottom,
            int imeBottom,
            boolean hasHostInsets,
            int hostLeft,
            int hostTop,
            int hostRight,
            int hostBottom,
            int fallbackStatusBarHeight) {
        int left = dialogLeft > 0 ? dialogLeft : hostLeft;
        int right = dialogRight > 0 ? dialogRight : hostRight;
        int top = dialogTop;
        if (top <= 0) {
            if (hostTop > 0) {
                top = hostTop;
            } else if (!hasHostInsets) {
                top = fallbackStatusBarHeight;
            }
        }
        int baseBottom = dialogBottom > 0 ? dialogBottom : hostBottom;
        int bottom = Math.max(baseBottom, imeBottom);
        return new HtmlSheetInsets(left, top, right, bottom);
    }
}
