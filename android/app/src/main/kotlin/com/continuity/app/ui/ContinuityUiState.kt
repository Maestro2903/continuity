package com.continuity.app.ui

data class ContinuityUiState(
    val model: String,
    val apiLevel: Int,
    val deviceId: String,
    val fingerprint: String,
    val isRunning: Boolean,
    val port: Int,
    val pin: String,
    val pairingStatus: String?,
    val pairedCount: Int,
    val shizukuGranted: Boolean,
    val shizukuStatus: String,
    val notificationsGranted: Boolean,
    val batteryUnrestricted: Boolean,
    val isFindingPhone: Boolean = false,
    val cameraMicGranted: Boolean = false,
    val isWebcamStreaming: Boolean = false
)
