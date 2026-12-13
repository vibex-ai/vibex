package com.longbridge.nsh;

import static org.junit.Assert.assertEquals;

import org.junit.Test;

public final class HtmlSheetInsetsTest {
    @Test
    public void usesLiveDialogInsetsWhenPresent() {
        HtmlSheetInsets resolved =
                HtmlSheetInsets.resolve(
                        12, 108, 16, 48, 0, true, 0, 96, 0, 42, 72);

        assertEquals(12, resolved.left);
        assertEquals(108, resolved.top);
        assertEquals(16, resolved.right);
        assertEquals(48, resolved.bottom);
    }

    @Test
    public void fallsBackToHostActivityInsetsWhenDialogReportsZeroTop() {
        HtmlSheetInsets resolved =
                HtmlSheetInsets.resolve(
                        0, 0, 0, 0, 0, true, 8, 114, 10, 56, 72);

        assertEquals(8, resolved.left);
        assertEquals(114, resolved.top);
        assertEquals(10, resolved.right);
        assertEquals(56, resolved.bottom);
    }

    @Test
    public void fallsBackToStatusBarDimenWhenHostInsetsAreUnavailable() {
        HtmlSheetInsets resolved =
                HtmlSheetInsets.resolve(
                        0, 0, 0, 0, 0, false, 0, 0, 0, 0, 84);

        assertEquals(0, resolved.left);
        assertEquals(84, resolved.top);
        assertEquals(0, resolved.right);
        assertEquals(0, resolved.bottom);
    }

    @Test
    public void keepsZeroTopWhenBothDialogAndHostReportVisibleZero() {
        HtmlSheetInsets resolved =
                HtmlSheetInsets.resolve(
                        0, 0, 0, 0, 0, true, 0, 0, 0, 0, 84);

        assertEquals(0, resolved.top);
    }

    @Test
    public void expandsBottomInsetForImeOverNavigationBar() {
        HtmlSheetInsets resolved =
                HtmlSheetInsets.resolve(
                        0, 108, 0, 48, 720, true, 0, 108, 0, 48, 72);

        assertEquals(108, resolved.top);
        assertEquals(720, resolved.bottom);
    }
}
