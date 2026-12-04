package ai.vibex.mobile.vscreen.core

import ai.vibex.mobile.vscreen.core.VScreenAppPolicy.AccessMode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VScreenAppPolicyTest {

    @Test
    fun vibexSelfPackageIsPermanentlyLockedEvenWithOverride() {
        assertTrue(VScreenAppPolicy.isSelfLocked("ai.vibex.mobile"))
        assertTrue(VScreenAppPolicy.isSelfLocked(" AI.VIBEX.MOBILE "))
        assertFalse(VScreenAppPolicy.isSelfLocked("com.example.notes"))

        val decision = VScreenAppPolicy.evaluatePure("ai.vibex.mobile", "allowed")
        assertEquals(AccessMode.BLOCKED, decision.mode)
        assertTrue(decision.locked)
        assertTrue(decision.isDefaultBlocked)
        assertFalse(decision.isOverridden)
        assertNotNull(decision.reason)
    }

    @Test
    fun defaultBlockedSensitiveAppsCanBeOverriddenByUser() {
        val pkg = "com.eg.android.AlipayGphone"
        assertTrue(VScreenAppPolicy.isDefaultBlocked(pkg))

        val defaultDecision = VScreenAppPolicy.evaluatePure(pkg, null)
        assertEquals(AccessMode.BLOCKED, defaultDecision.mode)
        assertTrue(defaultDecision.isDefaultBlocked)
        assertFalse(defaultDecision.isOverridden)
        assertFalse(defaultDecision.locked)

        val allowedOverride = VScreenAppPolicy.evaluatePure(pkg, "allowed")
        assertEquals(AccessMode.ALLOWED, allowedOverride.mode)
        assertTrue(allowedOverride.isDefaultBlocked)
        assertTrue(allowedOverride.isOverridden)
        assertNull(allowedOverride.reason)

        val readOnlyOverride = VScreenAppPolicy.evaluatePure(pkg, "read_only")
        assertEquals(AccessMode.READ_ONLY, readOnlyOverride.mode)
        assertTrue(readOnlyOverride.isOverridden)
        assertNotNull(readOnlyOverride.reason)
    }

    @Test
    fun regularAppDefaultsToAllowedAndHonorsBlockOverride() {
        val pkg = "com.example.notes"
        assertFalse(VScreenAppPolicy.isDefaultBlocked(pkg))

        val defaultDecision = VScreenAppPolicy.evaluatePure(pkg, null)
        assertEquals(AccessMode.ALLOWED, defaultDecision.mode)
        assertFalse(defaultDecision.isOverridden)
        assertNull(defaultDecision.reason)

        val blockedDecision = VScreenAppPolicy.evaluatePure(pkg, "blocked")
        assertEquals(AccessMode.BLOCKED, blockedDecision.mode)
        assertTrue(blockedDecision.isOverridden)
        assertNotNull(blockedDecision.reason)
    }

    @Test
    fun stableOrderComparatorSortsByLabelThenPackageName() {
        val keys = listOf(
            VScreenAppPolicy.AppOrderKey("Notes", "com.z.notes"),
            VScreenAppPolicy.AppOrderKey("Alipay", "com.eg.android.AlipayGphone"),
            VScreenAppPolicy.AppOrderKey("notes", "com.a.notes"),
        ).sortedWith(VScreenAppPolicy.STABLE_ORDER_COMPARATOR)

        assertEquals(
            listOf(
                "com.eg.android.AlipayGphone",
                "com.a.notes",
                "com.z.notes",
            ),
            keys.map { it.packageName },
        )
    }
}
