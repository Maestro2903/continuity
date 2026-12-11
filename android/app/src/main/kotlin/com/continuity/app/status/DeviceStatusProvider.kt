package com.continuity.app.status

import android.app.role.RoleManager
import android.companion.virtual.VirtualDeviceManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.media.AudioManager
import android.media.MediaCodecList
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiInfo
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.Build
import android.os.PowerManager
import android.view.WindowManager
import com.continuity.app.vdm.ShizukuTaskManager
import com.continuity.proto.AppInfo
import com.continuity.proto.AppListResponse
import com.continuity.proto.CapabilitiesResponse
import com.continuity.proto.DeviceInfo
import com.continuity.proto.DeviceStatusResponse

object DeviceStatusProvider {
    private const val ROLE_APP_STREAMING = "android.app.role.COMPANION_DEVICE_APP_STREAMING"

    fun buildDeviceInfo(deviceId: String): DeviceInfo {
        return DeviceInfo.newBuilder()
            .setDeviceId(deviceId)
            .setModel(Build.MODEL)
            .setOsVersion(Build.VERSION.RELEASE ?: "14")
            .setApiLevel(Build.VERSION.SDK_INT)
            .build()
    }

    fun getCapabilities(context: Context, deviceId: String): CapabilitiesResponse {
        val vdm = context.getSystemService(VirtualDeviceManager::class.java)
        val roleManager = context.getSystemService(RoleManager::class.java)
        val roleHeld = try {
            roleManager?.isRoleHeld(ROLE_APP_STREAMING) == true
        } catch (_: Exception) {
            false
        }

        val codecs = MediaCodecList(MediaCodecList.REGULAR_CODECS)
            .codecInfos
            .filter { it.isEncoder }
            .flatMap { it.supportedTypes.toList() }
            .filter { it.startsWith("video/") }
            .distinct()

        val wm = context.getSystemService(WindowManager::class.java)
        val bounds = wm?.maximumWindowMetrics?.bounds
        val dm = context.resources.displayMetrics
        val screenW = bounds?.width() ?: dm.widthPixels
        val screenH = bounds?.height() ?: dm.heightPixels
        val screenDpi = context.resources.configuration.densityDpi.takeIf { it > 0 } ?: dm.densityDpi

        return CapabilitiesResponse.newBuilder()
            .setDeviceInfo(buildDeviceInfo(deviceId))
            .setVdmAvailable(vdm != null)
            .setAppStreamingRoleHeld(roleHeld)
            .setNotificationAccessGranted(false)
            .addAllSupportedVideoCodecs(codecs)
            .setScreenWidth(screenW)
            .setScreenHeight(screenH)
            .setScreenDpi(screenDpi)
            .build()
    }

    fun getDeviceStatus(context: Context, deviceId: String): DeviceStatusResponse {
        val batteryIntent = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val level = batteryIntent?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = batteryIntent?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100
        val pct = if (level >= 0 && scale > 0) (level * 100) / scale else -1

        val status = batteryIntent?.getIntExtra(BatteryManager.EXTRA_STATUS, -1) ?: -1
        val isCharging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
            status == BatteryManager.BATTERY_STATUS_FULL

        val plugged = batteryIntent?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0
        val chargeSource = when (plugged) {
            BatteryManager.BATTERY_PLUGGED_AC -> "AC"
            BatteryManager.BATTERY_PLUGGED_USB -> "USB"
            BatteryManager.BATTERY_PLUGGED_WIRELESS -> "WIRELESS"
            else -> "NONE"
        }

        val pm = context.getSystemService(PowerManager::class.java)
        val screenOn = pm?.isInteractive == true

        val am = context.getSystemService(AudioManager::class.java)
        val mediaVolume = am?.getStreamVolume(AudioManager.STREAM_MUSIC) ?: 0
        val mediaVolumeMax = am?.getStreamMaxVolume(AudioManager.STREAM_MUSIC) ?: 15
        val mediaPlaying = am?.isMusicActive == true

        var wifiSsid = ""
        var wifiRssi = 0
        try {
            val cm = context.getSystemService(ConnectivityManager::class.java)
            val caps = cm?.getNetworkCapabilities(cm.activeNetwork)
            val info = caps?.transportInfo as? WifiInfo
            if (info != null) {
                wifiRssi = info.rssi
                val raw = info.ssid?.trim('"').orEmpty()
                if (raw.isNotEmpty() && raw != "<unknown ssid>") {
                    wifiSsid = raw
                }
            } else {
                @Suppress("DEPRECATION")
                val wm = context.applicationContext.getSystemService(WifiManager::class.java)
                @Suppress("DEPRECATION")
                val wInfo = wm?.connectionInfo
                if (wInfo != null) {
                    wifiRssi = wInfo.rssi
                    val raw = wInfo.ssid?.trim('"').orEmpty()
                    if (raw.isNotEmpty() && raw != "<unknown ssid>") {
                        wifiSsid = raw
                    }
                }
            }
        } catch (_: Exception) {
        }
        if (wifiSsid.isEmpty()) {
            wifiSsid = ShizukuTaskManager.getWifiSsid()
        }

        return DeviceStatusResponse.newBuilder()
            .setDeviceInfo(buildDeviceInfo(deviceId))
            .setBatteryPercent(pct)
            .setIsCharging(isCharging)
            .setChargeSource(chargeSource)
            .setScreenOn(screenOn)
            .setTimestampMs(System.currentTimeMillis())
            .setWifiSsid(wifiSsid)
            .setWifiRssiDbm(wifiRssi)
            .setMediaPlaying(mediaPlaying)
            .setMediaVolume(mediaVolume)
            .setMediaVolumeMax(mediaVolumeMax)
            .setFindPhoneActive(QuickActionHandler.isFindingPhone)
            .build()
    }

    fun getAppList(context: Context, includeSystem: Boolean): AppListResponse {
        val pm = context.packageManager
        val builder = AppListResponse.newBuilder()

        if (includeSystem) {
            val packages = pm.getInstalledApplications(PackageManager.GET_META_DATA)
            packages
                .map { app ->
                    val isSys = (app.flags and ApplicationInfo.FLAG_SYSTEM) != 0
                    val label = pm.getApplicationLabel(app).toString()
                    AppInfo.newBuilder()
                        .setPackageName(app.packageName)
                        .setLabel(label)
                        .setIsSystem(isSys)
                        .build()
                }
                .sortedBy { it.label.lowercase() }
                .forEach { builder.addApps(it) }
        } else {
            val launchIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
            val resolved = pm.queryIntentActivities(launchIntent, 0)
            val seen = HashSet<String>()
            resolved
                .mapNotNull { ri ->
                    val appInfo = ri.activityInfo?.applicationInfo ?: return@mapNotNull null
                    val pkg = appInfo.packageName
                    if (!seen.add(pkg)) return@mapNotNull null
                    val isSys = (appInfo.flags and ApplicationInfo.FLAG_SYSTEM) != 0
                    val label = ri.loadLabel(pm).toString()
                    AppInfo.newBuilder()
                        .setPackageName(pkg)
                        .setLabel(label)
                        .setIsSystem(isSys)
                        .build()
                }
                .sortedBy { it.label.lowercase() }
                .forEach { builder.addApps(it) }
        }

        return builder.build()
    }
}
