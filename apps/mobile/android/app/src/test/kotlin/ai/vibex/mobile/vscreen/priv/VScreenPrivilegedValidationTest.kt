package ai.vibex.mobile.vscreen.priv

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VScreenPrivilegedValidationTest {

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
