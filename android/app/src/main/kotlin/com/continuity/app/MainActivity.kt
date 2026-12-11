package com.continuity.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.net.Uri
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.Crossfade
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.continuity.app.link.CertStore
import com.continuity.app.link.DeviceLinkService
import com.continuity.app.status.QuickActionHandler
import com.continuity.app.ui.ContinuityTheme
import com.continuity.app.ui.ContinuityUiState
import com.continuity.app.ui.DashboardScreen
import com.continuity.app.ui.PairingScannerScreen
import com.continuity.app.ui.SetupScreen
import com.continuity.app.vdm.ShizukuTaskManager

class MainActivity : ComponentActivity() {
    private lateinit var certStore: CertStore
    private var uiState by mutableStateOf<ContinuityUiState?>(null)
    private var showSetup by mutableStateOf(false)
    private var scannerWindow by mutableStateOf<Any?>(null)

    private val notifLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) {
        refreshUi()
    }

    private val cameraMicLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) {
        refreshUi()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        certStore = CertStore(this)

        ShizukuTaskManager.init(this)
        ShizukuTaskManager.onStatusChanged = {
            runOnUiThread { refreshUi() }
        }
        DeviceLinkService.onStateChanged = {
            runOnUiThread { refreshUi() }
        }

        startForegroundService(Intent(this, DeviceLinkService::class.java))
        refreshUi()

        val initialNotifs = checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
        showSetup = !initialNotifs || !ShizukuTaskManager.hasPermission() ||
            !isIgnoringBatteryOptimizations() || certStore.pinnedClientCount() == 0

        if (!initialNotifs) {
            notifLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        ShizukuTaskManager.requestPermissionIfNeeded()

        setContent {
            ContinuityTheme {
                val window = scannerWindow
                if (window != null) {
                    PairingScannerScreen(
                        lifecycleOwner = this@MainActivity,
                        onClose = { scannerWindow = null },
                        onScan = { text ->
                            DeviceLinkService.scanPairingQr(window, text).also { error ->
                                if (error == null) scannerWindow = null
                            }
                        }
                    )
                    return@ContinuityTheme
                }
                val state = uiState ?: buildState()
                Crossfade(targetState = showSetup, label = "rootScreen") { inSetup ->
                    if (inSetup) {
                        SetupScreen(
                            state = state,
                            onRequestNotifications = {
                                notifLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                            },
                            onRequestShizuku = {
                                ShizukuTaskManager.requestPermissionIfNeeded()
                                refreshUi()
                            },
                            onOpenShizukuApp = {
                                val launch = packageManager.getLaunchIntentForPackage("moe.shizuku.privileged.api")
                                if (launch != null) {
                                    startActivity(launch)
                                } else {
                                    Toast.makeText(this, "Shizuku app not installed", Toast.LENGTH_SHORT).show()
                                }
                            },
                            onRequestBattery = { requestUnrestrictedBattery() },
                            onPairComputer = { scannerWindow = DeviceLinkService.openPairingWindow() },
                            onContinue = { showSetup = false }
                        )
                    } else {
                        DashboardScreen(
                            state = state,
                            onPairComputer = { scannerWindow = DeviceLinkService.openPairingWindow() },
                            onClearPeers = {
                                DeviceLinkService.clearPairedClients(certStore)
                                refreshUi()
                            },
                            onRequestShizuku = {
                                ShizukuTaskManager.requestPermissionIfNeeded()
                                refreshUi()
                            },
                            onRequestBattery = { requestUnrestrictedBattery() },
                            onRequestCameraMic = {
                                cameraMicLauncher.launch(
                                    arrayOf(Manifest.permission.CAMERA, Manifest.permission.RECORD_AUDIO)
                                )
                            },
                            onOpenSetup = { showSetup = true }
                        )
                    }
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        refreshUi()
    }

    override fun onDestroy() {
        DeviceLinkService.onStateChanged = null
        ShizukuTaskManager.onStatusChanged = null
        super.onDestroy()
    }

    private fun isIgnoringBatteryOptimizations(): Boolean {
        val pm = getSystemService(PowerManager::class.java) ?: return true
        return pm.isIgnoringBatteryOptimizations(packageName)
    }

    private fun requestUnrestrictedBattery() {
        runCatching {
            startActivity(
                Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
                    data = Uri.parse("package:$packageName")
                }
            )
        }.onFailure {
            startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
        }
    }

    private fun buildState(): ContinuityUiState {
        val notifs = checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
        val camMic = checkSelfPermission(Manifest.permission.CAMERA) ==
            PackageManager.PERMISSION_GRANTED &&
            checkSelfPermission(Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
        return ContinuityUiState(
            model = Build.MODEL,
            apiLevel = Build.VERSION.SDK_INT,
            deviceId = certStore.getOrCreateDeviceId(),
            fingerprint = certStore.serverFingerprintHex().take(16),
            isRunning = DeviceLinkService.isRunning,
            port = DeviceLinkService.currentPort,
            pin = DeviceLinkService.currentPin,
            pairingStatus = DeviceLinkService.pairingStatus,
            pairedCount = certStore.pinnedClientCount(),
            shizukuGranted = ShizukuTaskManager.hasPermission(),
            shizukuStatus = ShizukuTaskManager.statusString(),
            notificationsGranted = notifs,
            batteryUnrestricted = isIgnoringBatteryOptimizations(),
            isFindingPhone = QuickActionHandler.isFindingPhone,
            cameraMicGranted = camMic,
            isWebcamStreaming = DeviceLinkService.isWebcamStreaming
        )
    }

    private fun refreshUi() {
        uiState = buildState()
    }
}
