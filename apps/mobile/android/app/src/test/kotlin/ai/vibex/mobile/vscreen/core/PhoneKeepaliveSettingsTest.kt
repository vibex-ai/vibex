package ai.vibex.mobile.vscreen.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PhoneKeepaliveSettingsTest {

    @Test
    fun onePlusOppoRealmeTargetsColorOsPowerManagementThenAppDetails() {
        val targets = PhoneRpcDispatcher.buildAppKeepaliveTargets(
            manufacturer = "OnePlus",
            brand = "OnePlus",
            packageName = "ai.vibex.mobile",
            appLabel = "Vibex",
            uid = 10245,
        )
        assertEquals(3, targets.size)
        assertEquals("com.oplus.battery", targets[0].componentPackage)
        assertEquals(
            "com.oplus.powermanager.fuelgaue.PowerUsageModelActivity",
            targets[0].componentClass,
        )
        assertEquals("ai.vibex.mobile", targets[0].stringExtras["pkg_name"])
        assertEquals("Vibex", targets[0].stringExtras["app_name"])
        assertEquals(10245, targets[0].intExtras["uid"])

        assertEquals("com.coloros.oppoguardelf", targets[1].componentPackage)
        assertEquals("android.settings.APPLICATION_DETAILS_SETTINGS", targets.last().action)
        assertEquals("package:ai.vibex.mobile", targets.last().dataUri)
    }

    @Test
    fun xiaomiRedmiTargetsPowerKeeperHiddenAppsConfigThenAppDetails() {
        val targets = PhoneRpcDispatcher.buildAppKeepaliveTargets(
            manufacturer = "Xiaomi",
            brand = "Redmi",
            packageName = "ai.vibex.mobile",
            appLabel = "Vibex",
            uid = 10100,
        )
        assertEquals(2, targets.size)
        assertEquals("com.miui.powerkeeper", targets[0].componentPackage)
        assertEquals(
            "com.miui.powerkeeper.ui.HiddenAppsConfigActivity",
            targets[0].componentClass,
        )
        assertEquals("ai.vibex.mobile", targets[0].stringExtras["package_name"])
        assertEquals("Vibex", targets[0].stringExtras["package_label"])
        assertEquals("android.settings.APPLICATION_DETAILS_SETTINGS", targets.last().action)
    }

    @Test
    fun honorAndHuaweiIncludeStartupManagersThenAppDetails() {
        val honorTargets = PhoneRpcDispatcher.buildAppKeepaliveTargets(
            manufacturer = "HONOR",
            brand = "HONOR",
            packageName = "ai.vibex.mobile",
            appLabel = "Vibex",
            uid = 10100,
        )
        assertEquals("com.hihonor.systemmanager", honorTargets[0].componentPackage)
        assertTrue(honorTargets.any { it.componentPackage == "com.huawei.systemmanager" })
        assertEquals("android.settings.APPLICATION_DETAILS_SETTINGS", honorTargets.last().action)

        val huaweiTargets = PhoneRpcDispatcher.buildAppKeepaliveTargets(
            manufacturer = "HUAWEI",
            brand = "HUAWEI",
            packageName = "ai.vibex.mobile",
            appLabel = "Vibex",
            uid = 10100,
        )
        assertEquals("com.huawei.systemmanager", huaweiTargets[0].componentPackage)
        assertEquals("android.settings.APPLICATION_DETAILS_SETTINGS", huaweiTargets.last().action)
    }

    @Test
    fun vivoAndMeizuIncludeOemPowerManagersThenAppDetails() {
        val vivoTargets = PhoneRpcDispatcher.buildAppKeepaliveTargets(
            manufacturer = "vivo",
            brand = "iQOO",
            packageName = "ai.vibex.mobile",
            appLabel = "Vibex",
            uid = 10100,
        )
        assertEquals("com.iqoo.powersaving", vivoTargets[0].componentPackage)
        assertEquals("com.vivo.abe", vivoTargets[1].componentPackage)
        assertEquals("android.settings.APPLICATION_DETAILS_SETTINGS", vivoTargets.last().action)

        val meizuTargets = PhoneRpcDispatcher.buildAppKeepaliveTargets(
            manufacturer = "Meizu",
            brand = "Meizu",
            packageName = "ai.vibex.mobile",
            appLabel = "Vibex",
            uid = 10100,
        )
        assertEquals("com.meizu.safe", meizuTargets[0].componentPackage)
        assertEquals("android.settings.APPLICATION_DETAILS_SETTINGS", meizuTargets.last().action)
    }

    @Test
    fun genericAndroidDevicesFallBackDirectlyToAppDetailsSettings() {
        val pixelTargets = PhoneRpcDispatcher.buildAppKeepaliveTargets(
            manufacturer = "Google",
            brand = "google",
            packageName = "ai.vibex.mobile",
            appLabel = "Vibex",
            uid = 10100,
        )
        assertEquals(1, pixelTargets.size)
        assertEquals("android.settings.APPLICATION_DETAILS_SETTINGS", pixelTargets[0].action)
        assertEquals("package:ai.vibex.mobile", pixelTargets[0].dataUri)
    }
}
