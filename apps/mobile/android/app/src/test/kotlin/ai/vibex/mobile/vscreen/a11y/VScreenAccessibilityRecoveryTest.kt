package ai.vibex.mobile.vscreen.a11y

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VScreenAccessibilityRecoveryTest {

    private val pkg = "ai.vibex.mobile"
    private val cls = VScreenAccessibilityRecovery.SERVICE_CLASS_NAME
    private val fullEntry = "$pkg/$cls"
    private val shortEntry = "$pkg/.vscreen.a11y.VScreenAccessibilityService"

    @Test
    fun normalizesFullAndShortComponentNames() {
        assertEquals(
            pkg to cls,
            VScreenAccessibilityRecovery.normalizeComponentName(fullEntry),
        )
        assertEquals(
            pkg to cls,
            VScreenAccessibilityRecovery.normalizeComponentName(shortEntry),
        )
        assertEquals(
            "com.example.tool" to "com.example.tool.MyService",
            VScreenAccessibilityRecovery.normalizeComponentName(" com.example.tool/.MyService "),
        )

        assertNull(VScreenAccessibilityRecovery.normalizeComponentName(""))
        assertNull(VScreenAccessibilityRecovery.normalizeComponentName("ai.vibex.mobile"))
        assertNull(VScreenAccessibilityRecovery.normalizeComponentName("ai.vibex.mobile/"))
        assertNull(VScreenAccessibilityRecovery.normalizeComponentName("/.Service"))
        assertNull(VScreenAccessibilityRecovery.normalizeComponentName("a/b/c"))
    }

    @Test
    fun detectsServiceComponentInBothFullAndShortForms() {
        assertTrue(VScreenAccessibilityRecovery.containsServiceComponent(fullEntry, pkg, cls))
        assertTrue(VScreenAccessibilityRecovery.containsServiceComponent(shortEntry, pkg, cls))
        assertTrue(
            VScreenAccessibilityRecovery.containsServiceComponent(
                "com.other.app/.OtherA11y:$shortEntry:org.third/.Svc",
                pkg,
                cls,
            ),
        )

        assertFalse(VScreenAccessibilityRecovery.containsServiceComponent(null, pkg, cls))
        assertFalse(VScreenAccessibilityRecovery.containsServiceComponent("", pkg, cls))
        assertFalse(
            VScreenAccessibilityRecovery.containsServiceComponent(
                "com.other.app/.OtherA11y:ai.vibex.mobile/.OtherService",
                pkg,
                cls,
            ),
        )
    }

    @Test
    fun removesOnlyVibexWhilePreservingOtherEnabledServicesVerbatim() {
        val setting = "com.other.app/.OtherA11y:$shortEntry:org.third/org.third.Svc:$fullEntry"
        assertEquals(
            "com.other.app/.OtherA11y:org.third/org.third.Svc",
            VScreenAccessibilityRecovery.removeServiceComponent(setting, pkg, cls),
        )
        assertEquals(
            "",
            VScreenAccessibilityRecovery.removeServiceComponent(fullEntry, pkg, cls),
        )
        assertEquals(
            "com.other.app/.OtherA11y",
            VScreenAccessibilityRecovery.removeServiceComponent("com.other.app/.OtherA11y", pkg, cls),
        )
    }

    @Test
    fun appendsVibexWithoutDuplicates() {
        assertEquals(
            fullEntry,
            VScreenAccessibilityRecovery.appendServiceComponent(null, pkg, cls),
        )
        assertEquals(
            fullEntry,
            VScreenAccessibilityRecovery.appendServiceComponent("", pkg, cls),
        )
        assertEquals(
            "com.other.app/.OtherA11y:$fullEntry",
            VScreenAccessibilityRecovery.appendServiceComponent("com.other.app/.OtherA11y", pkg, cls),
        )
        // Idempotent when already present in short or full form.
        assertEquals(
            "com.other.app/.OtherA11y:$shortEntry",
            VScreenAccessibilityRecovery.appendServiceComponent(
                "com.other.app/.OtherA11y:$shortEntry",
                pkg,
                cls,
            ),
        )
    }
}
