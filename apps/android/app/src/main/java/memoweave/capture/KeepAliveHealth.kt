package memoweave.capture

import android.app.Activity
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings

enum class DeviceOem(
    val displayLabel: String,
    val checklistSteps: List<String>,
) {
    XIAOMI_HYPEROS(
        displayLabel = "Xiaomi / HyperOS 后台保活建议",
        checklistSteps = listOf(
            "关闭省电策略限制（在省电策略中选择「无限制」）",
            "允许「织记」后台自启动",
            "多任务界面下拉或长按锁定「织记」",
        ),
    ),
    XIAOMI_MIUI(
        displayLabel = "Xiaomi / MIUI 后台保活建议",
        checklistSteps = listOf(
            "关闭省电策略限制（选择「无限制」）",
            "允许「织记」后台自启动",
            "多任务界面长按锁定「织记」",
        ),
    ),
    HUAWEI_HONOR(
        displayLabel = "Huawei / Honor 后台保活建议",
        checklistSteps = listOf(
            "关闭应用启动「自动管理」，勾选允许自启动与后台活动",
            "电池优化中将「织记」设为「不允许」",
            "多任务界面下拉锁定「织记」",
        ),
    ),
    OPPO_COLOROS(
        displayLabel = "OPPO / ColorOS 后台保活建议",
        checklistSteps = listOf(
            "耗电管理中开启「允许完全后台行为」",
            "权限管理中允许「织记」自启动",
            "多任务界面点击右上角锁定「织记」",
        ),
    ),
    VIVO_ORIGINOS(
        displayLabel = "vivo / OriginOS 后台保活建议",
        checklistSteps = listOf(
            "电池后台耗电管理设为「允许后台高耗电」",
            "应用管理中允许「织记」后台自启动",
            "多任务界面下拉锁定「织记」",
        ),
    ),
    SAMSUNG_ONEUI(
        displayLabel = "Samsung / One UI 后台保活建议",
        checklistSteps = listOf(
            "应用电池设置选择「不受限制」",
            "将「织记」移出后台休眠与深度休眠列表",
            "多任务界面长按图标选择「保持打开」",
        ),
    ),
    GENERIC_ANDROID(
        displayLabel = "Android 后台保活建议",
        checklistSteps = listOf(
            "关闭电池优化限制（设为「不受限制」）",
            "保持「织记」常驻通知权限开启",
            "多任务界面锁定「织记」防止系统回收",
        ),
    ),
}

data class KeepAliveSnapshot(
    val oem: DeviceOem,
    val manufacturer: String,
    val brand: String,
    val ignoringBatteryOptimizations: Boolean,
    val notificationsEnabled: Boolean,
) {
    val isHealthy: Boolean get() = ignoringBatteryOptimizations && notificationsEnabled
    val oemLabel: String get() = oem.displayLabel
    val checklistSteps: List<String> get() = oem.checklistSteps
}

data class OemIntentTarget(
    val pkg: String,
    val activityClass: String,
    val extras: Map<String, String> = emptyMap(),
)

fun detectDeviceOem(
    manufacturer: String?,
    brand: String?,
    display: String? = null,
    fingerprint: String? = null,
    miOsVersionName: String? = null,
    sdkInt: Int = 34,
): DeviceOem {
    val token = listOfNotNull(manufacturer, brand).joinToString(" ").lowercase()
    return when {
        "xiaomi" in token || "redmi" in token || "poco" in token || "blackshark" in token -> {
            val osHint = listOfNotNull(miOsVersionName, display, fingerprint).joinToString(" ").lowercase()
            val isExplicitMiui = ("miui" in osHint || Regex("""\bv1[0-4]\.""").containsMatchIn(osHint)) &&
                "hyperos" !in osHint && !osHint.contains("os1.") && !osHint.contains("os2.")
            if (isExplicitMiui && miOsVersionName.isNullOrBlank()) DeviceOem.XIAOMI_MIUI
            else if (sdkInt < 33 && miOsVersionName.isNullOrBlank() && "hyperos" !in osHint) DeviceOem.XIAOMI_MIUI
            else DeviceOem.XIAOMI_HYPEROS
        }
        "huawei" in token || "honor" in token -> DeviceOem.HUAWEI_HONOR
        "oppo" in token || "oneplus" in token || "realme" in token -> DeviceOem.OPPO_COLOROS
        "vivo" in token || "iqoo" in token -> DeviceOem.VIVO_ORIGINOS
        "samsung" in token -> DeviceOem.SAMSUNG_ONEUI
        else -> DeviceOem.GENERIC_ANDROID
    }
}

fun buildOemPowerIntentTargets(oem: DeviceOem, packageName: String): List<OemIntentTarget> = when (oem) {
    DeviceOem.XIAOMI_HYPEROS, DeviceOem.XIAOMI_MIUI -> listOf(
        OemIntentTarget("com.miui.securitycenter", "com.miui.permcenter.autostart.AutoStartManagementActivity"),
        OemIntentTarget(
            "com.miui.powerkeeper",
            "com.miui.powerkeeper.ui.HiddenAppsConfigActivity",
            mapOf("package_name" to packageName, "package_label" to "织记"),
        ),
        OemIntentTarget("com.miui.securitycenter", "com.miui.powercenter.PowerHideModeActivity"),
        OemIntentTarget("com.miui.securitycenter", "com.miui.powercenter.PowerSettings"),
    )
    DeviceOem.HUAWEI_HONOR -> listOf(
        OemIntentTarget("com.huawei.systemmanager", "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity"),
        OemIntentTarget("com.huawei.systemmanager", "com.huawei.systemmanager.optimize.process.ProtectActivity"),
    )
    DeviceOem.OPPO_COLOROS -> listOf(
        OemIntentTarget("com.coloros.safecenter", "com.coloros.safecenter.permission.startup.StartupAppListActivity"),
        OemIntentTarget("com.oplus.battery", "com.oplus.powermanager.fuelgaue.PowerUsageModelActivity"),
    )
    DeviceOem.VIVO_ORIGINOS -> listOf(
        OemIntentTarget("com.iqoo.secure", "com.iqoo.secure.ui.phoneoptimize.BgStartUpManager"),
        OemIntentTarget("com.vivo.permissionmanager", "com.vivo.permissionmanager.activity.BgStartUpManagerActivity"),
    )
    DeviceOem.SAMSUNG_ONEUI -> listOf(
        OemIntentTarget("com.samsung.android.lool", "com.samsung.android.sm.battery.ui.BatteryActivity"),
        OemIntentTarget("com.samsung.android.sm_cn", "com.samsung.android.sm.battery.ui.BatteryActivity"),
    )
    DeviceOem.GENERIC_ANDROID -> emptyList()
}

object KeepAliveHealth {
    fun inspect(context: Context): KeepAliveSnapshot {
        val power = context.getSystemService(PowerManager::class.java)
        val ignoringBattery = runCatching {
            power?.isIgnoringBatteryOptimizations(context.packageName) == true
        }.getOrDefault(false)
        val notifications = context.getSystemService(NotificationManager::class.java)
        val notifOk = runCatching {
            val enabled = notifications?.areNotificationsEnabled() == true
            val channelBlocked = notifications?.getNotificationChannel(CaptureService.CHANNEL)?.importance ==
                NotificationManager.IMPORTANCE_NONE
            enabled && !channelBlocked
        }.getOrDefault(false)
        val oem = detectDeviceOem(
            manufacturer = Build.MANUFACTURER,
            brand = Build.BRAND,
            display = Build.DISPLAY,
            fingerprint = Build.FINGERPRINT,
            miOsVersionName = readSystemProperty("ro.mi.os.version.name"),
            sdkInt = Build.VERSION.SDK_INT,
        )
        return KeepAliveSnapshot(
            oem = oem,
            manufacturer = Build.MANUFACTURER.orEmpty(),
            brand = Build.BRAND.orEmpty(),
            ignoringBatteryOptimizations = ignoringBattery,
            notificationsEnabled = notifOk,
        )
    }

    fun requestBatteryOptimizationWhitelist(context: Context): String? {
        val pkgUri = Uri.parse("package:${context.packageName}")
        val direct = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, pkgUri)
        if (tryStartActivity(context, direct)) return null
        val listIntent = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
        if (tryStartActivity(context, listIntent)) {
            return "请在列表中找到「织记」并选择不受限制"
        }
        if (tryStartActivity(context, appDetailsIntent(context))) {
            return "已打开应用详情，请在「省电策略 / 电池」中选择无限制"
        }
        return "未能直接跳转系统电池页面，请前往系统设置手动放行"
    }

    fun openOemAutoStartOrPowerSettings(context: Context, oem: DeviceOem): String? {
        val targets = buildOemPowerIntentTargets(oem, context.packageName)
        for (target in targets) {
            val intent = Intent().apply {
                component = ComponentName(target.pkg, target.activityClass)
                target.extras.forEach { (k, v) -> putExtra(k, v) }
            }
            if (tryStartActivity(context, intent)) return null
        }
        if (tryStartActivity(context, appDetailsIntent(context))) {
            return "已打开应用详情，请在「自启动」与「省电策略」中放行"
        }
        return "请前往手机系统设置中开启「织记」自启动与无限制省电策略"
    }

    private fun appDetailsIntent(context: Context): Intent = Intent(
        Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
        Uri.parse("package:${context.packageName}"),
    )

    private fun tryStartActivity(context: Context, intent: Intent): Boolean {
        if (context !is Activity) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        return runCatching {
            context.startActivity(intent)
            true
        }.getOrDefault(false)
    }

    private fun readSystemProperty(key: String): String? = runCatching {
        val cls = Class.forName("android.os.SystemProperties")
        val method = cls.getMethod("get", String::class.java, String::class.java)
        (method.invoke(null, key, "") as? String)?.trim()?.takeIf { it.isNotEmpty() }
    }.getOrNull()
}
