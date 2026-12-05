package ai.vibex.mobile.vscreen.priv

import ai.vibex.mobile.vscreen.adb.WirelessAdbCoordinator
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VScreenPrivilegedValidationTest {

    @Test
    fun shellLaunchCommandRotatesNonEmptyPreviousLogBeforeTruncating() {
        val cmd = PrivilegeBridge.buildShellLaunchCommand(
            packageName = "ai.vibex.mobile",
            apkPath = "/data/app/base.apk",
            oneTimeToken = "tok123",
            daemonSecret = "sec456",
        )
        val rotateIdx = cmd.indexOf("mv '${VScreenShellMain.LOG_FILE_PATH}' '${VScreenShellMain.PREV_LOG_FILE_PATH}'")
        val truncIdx = cmd.indexOf(": > '${VScreenShellMain.LOG_FILE_PATH}'")
        assertTrue("Expected log rotation in launch command: $cmd", rotateIdx >= 0)
        assertTrue("Expected log truncation after rotation in launch command: $cmd", truncIdx > rotateIdx)
        assertTrue("Expected prev log chmod 0644 in launch command: $cmd", cmd.contains("chmod 0644 '${VScreenShellMain.PREV_LOG_FILE_PATH}'"))
    }

    @Test
    fun defersUnreadyOnDaemonDeathOnlyWhenSilentRecoveryChannelExists() {
        assertTrue(
            WirelessAdbCoordinator.shouldDeferUnreadyOnDaemonDeath(
                apiSupported = true,
                enabledByUser = true,
                pairingActive = false,
                localTcpEnableInFlight = false,
                localTcpPortOpen = true,
                localTcpAuthorized = false,
                adbPaired = false,
            ),
        )
        assertTrue(
            WirelessAdbCoordinator.shouldDeferUnreadyOnDaemonDeath(
                apiSupported = true,
                enabledByUser = true,
                pairingActive = false,
                localTcpEnableInFlight = false,
                localTcpPortOpen = false,
                localTcpAuthorized = true,
                adbPaired = false,
            ),
        )
        assertTrue(
            WirelessAdbCoordinator.shouldDeferUnreadyOnDaemonDeath(
                apiSupported = true,
                enabledByUser = true,
                pairingActive = false,
                localTcpEnableInFlight = false,
                localTcpPortOpen = false,
                localTcpAuthorized = false,
                adbPaired = true,
            ),
        )
        // No recovery channel -> do not defer unready.
        assertFalse(
            WirelessAdbCoordinator.shouldDeferUnreadyOnDaemonDeath(
                apiSupported = true,
                enabledByUser = true,
                pairingActive = false,
                localTcpEnableInFlight = false,
                localTcpPortOpen = false,
                localTcpAuthorized = false,
                adbPaired = false,
            ),
        )
        // Disabled by user or unsupported API -> never defer unready.
        assertFalse(
            WirelessAdbCoordinator.shouldDeferUnreadyOnDaemonDeath(
                apiSupported = true,
                enabledByUser = false,
                pairingActive = false,
                localTcpEnableInFlight = false,
                localTcpPortOpen = true,
                localTcpAuthorized = true,
                adbPaired = true,
            ),
        )
        assertFalse(
            WirelessAdbCoordinator.shouldDeferUnreadyOnDaemonDeath(
                apiSupported = false,
                enabledByUser = true,
                pairingActive = false,
                localTcpEnableInFlight = false,
                localTcpPortOpen = true,
                localTcpAuthorized = true,
                adbPaired = true,
            ),
        )
        // Interactive pairing or local-TCP activation in flight -> do not defer.
        assertFalse(
            WirelessAdbCoordinator.shouldDeferUnreadyOnDaemonDeath(
                apiSupported = true,
                enabledByUser = true,
                pairingActive = true,
                localTcpEnableInFlight = false,
                localTcpPortOpen = true,
                localTcpAuthorized = true,
                adbPaired = true,
            ),
        )
    }

    @Test
    fun localTcpActionAuthorizesEvenWhenDaemonAlreadyActive() {
        assertEquals(
            PrivilegeBridge.LocalTcpAction.REUSE_EXISTING,
            PrivilegeBridge.decideLocalTcpAction(
                hasExistingService = true,
                requireLocalAuth = false,
            ),
        )
        assertEquals(
            PrivilegeBridge.LocalTcpAction.AUTHORIZE_ONLY,
            PrivilegeBridge.decideLocalTcpAction(
                hasExistingService = true,
                requireLocalAuth = true,
            ),
        )
        assertEquals(
            PrivilegeBridge.LocalTcpAction.BOOTSTRAP_DAEMON,
            PrivilegeBridge.decideLocalTcpAction(
                hasExistingService = false,
                requireLocalAuth = false,
            ),
        )
        assertEquals(
            PrivilegeBridge.LocalTcpAction.BOOTSTRAP_DAEMON,
            PrivilegeBridge.decideLocalTcpAction(
                hasExistingService = false,
                requireLocalAuth = true,
            ),
        )
    }

    @Test
    fun acceptsValidAndroidPackageNames() {
        val valid = listOf(
            "com.example.notes",
            "com.eg.android.AlipayGphone",
            "org.mozilla.firefox_beta",
            "ai.vibex.mobile",
            "a.b",
            "com.example.v2_app",
        )
        for (pkg in valid) {
            assertTrue("Expected valid package: $pkg", VScreenPrivilegedService.isValidPackageName(pkg))
        }
    }

    @Test
    fun rejectsMalformedAndShellInjectionPackageNames() {
        val invalid = listOf(
            "",
            "singleword",
            " com.example.notes",
            "com.example.notes ",
            "com.example..notes",
            "com.example.",
            ".com.example",
            "123.example.app",
            "com.example;id",
            "com.example$(whoami)",
            "com.example`id`",
            "com.example|cat",
            "com.example && reboot",
            "com.example/MainActivity",
            "com.example.notes\nid",
            "com.example'quote",
            "com.example\"quote",
            "a." + "b".repeat(260),
        )
        for (pkg in invalid) {
            assertFalse("Expected invalid package: $pkg", VScreenPrivilegedService.isValidPackageName(pkg))
        }
    }

    @Test
    fun validatesComponentNamesStrictly() {
        assertTrue(VScreenPrivilegedService.isValidComponentName("com.example.notes/.MainActivity"))
        assertTrue(VScreenPrivilegedService.isValidComponentName("com.example.notes/com.example.notes.MainActivity"))
        assertTrue(VScreenPrivilegedService.isValidComponentName("com.example.notes/.ui.Home\$Inner"))

        val invalid = listOf(
            "",
            "com.example.notes",
            "com.example.notes/",
            "/MainActivity",
            "com.example.notes/a/b",
            "com.example;id/.MainActivity",
            "com.example.notes/.Main;id",
            "com.example.notes/.Main$(whoami)",
            " com.example.notes/.MainActivity",
            "com.example.notes/.MainActivity ",
            "com.example.notes/.Main Activity",
        )
        for (component in invalid) {
            assertFalse(
                "Expected invalid component: $component",
                VScreenPrivilegedService.isValidComponentName(component),
            )
        }
    }
}
