package com.continuity.app.link

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Intent
import android.os.IBinder
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import com.continuity.app.cast.AppCastManager
import com.continuity.app.handoff.ClipboardSyncManager
import com.continuity.app.handoff.UrlHandoffHandler
import com.continuity.app.status.DeviceStatusProvider
import com.continuity.app.status.QuickActionHandler
import com.continuity.app.webcam.WebcamStreamer
import com.continuity.proto.Envelope
import com.continuity.proto.ErrorResponse
import com.continuity.proto.PairResponse
import com.continuity.proto.StopAppResponse
import com.google.protobuf.ByteString
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.Executors
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

class DeviceLinkService : Service() {
    companion object {
        private const val TAG = "DeviceLinkService"
        private const val CHANNEL_ID = "continuity_link_channel"
        private const val NOTIF_ID = 1001
        const val ACTION_ROTATE_PIN = "com.continuity.app.ROTATE_PIN"

        @Volatile
        var currentPort: Int = 0
            private set

        @Volatile
        var currentPin: String = ""
            private set

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        var isWebcamStreaming: Boolean = false
            private set

        @Volatile
        var onStateChanged: (() -> Unit)? = null

        private val pairingLock = Any()
        private var pairingDeadline = 0L
        private var failedAttempts = 0
        private var pairingWindow: Any? = null
        private var scannedQr: PairingQr? = null
        private var pairedName: String? = null

        private val pairingHandler = Handler(Looper.getMainLooper())
        private val expirePairing = Runnable {
            synchronized(pairingLock) {
                if (SystemClock.elapsedRealtime() >= pairingDeadline) closePairingLocked()
            }
            onStateChanged?.invoke()
        }

        val pairingStatus: String?
            get() = synchronized(pairingLock) {
                scannedQr?.let { "Waiting for ${it.name}..." }
                    ?: pairedName?.let { "Paired with $it" }
            }

        fun openPairingWindow(): Any {
            val window = synchronized(pairingLock) {
                closePairingLocked()
                pairedName = null
                currentPin = generatePin()
                failedAttempts = 0
                pairingDeadline = SystemClock.elapsedRealtime() + 300_000L
                Any().also { pairingWindow = it }
            }
            pairingHandler.removeCallbacks(expirePairing)
            pairingHandler.postDelayed(expirePairing, 300_000L)
            onStateChanged?.invoke()
            return window
        }

        fun scanPairingQr(window: Any, text: String): String? {
            val qr = PairingQr.parse(text) ?: return "Invalid pairing QR code. Scan the code shown by Continuity."
            val stored = synchronized(pairingLock) {
                if (pairingWindow !== window || SystemClock.elapsedRealtime() >= pairingDeadline ||
                    scannedQr != null
                ) {
                    qr.secret.fill(0)
                    false
                } else {
                    scannedQr = qr
                    true
                }
            }
            if (!stored) return "Pairing window closed or already scanned. Start pairing again."
            onStateChanged?.invoke()
            return null
        }

        fun clearPairedClients(certStore: CertStore) {
            synchronized(pairingLock) {
                certStore.clearPinnedClients()
                pairedName = null
            }
            QuicTransport.disconnectPeers()
        }

        private fun closePairingLocked() {
            scannedQr?.secret?.fill(0)
            scannedQr = null
            pairingWindow = null
            pairingDeadline = 0L
            currentPin = ""
        }

        private fun generatePin(): String {
            val code = SecureRandom().nextInt(1_000_000)
            return code.toString().padStart(6, '0')
        }
    }

    private lateinit var certStore: CertStore
    private lateinit var nsdAdvertiser: NsdAdvertiser
    private lateinit var appCastManager: AppCastManager
    private lateinit var clipboardSyncManager: ClipboardSyncManager
    private lateinit var webcamStreamer: WebcamStreamer
    private var wifiLock: android.net.wifi.WifiManager.WifiLock? = null
    private val acceptExecutor = Executors.newSingleThreadExecutor()

    override fun onCreate() {
        super.onCreate()
        certStore = CertStore(this)
        nsdAdvertiser = NsdAdvertiser(this)
        appCastManager = AppCastManager(this)
        clipboardSyncManager = ClipboardSyncManager(this)
        webcamStreamer = WebcamStreamer(this)
        appCastManager.onVirtualDeviceCreated = { vd ->
            clipboardSyncManager.attachVirtualDevice(vd)
        }
        createNotificationChannel()
        startForeground(
            NOTIF_ID,
            buildNotification("Starting DeviceLink..."),
            android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
        )
        acquireWifiLock()
        startServer()
        clipboardSyncManager.start()
    }

    private fun acquireWifiLock() {
        runCatching {
            val wm = applicationContext.getSystemService(android.net.wifi.WifiManager::class.java) ?: return
            @Suppress("DEPRECATION")
            val lock = wm.createWifiLock(
                android.net.wifi.WifiManager.WIFI_MODE_FULL_LOW_LATENCY,
                "ProjectContinuity:QuicLink"
            ).apply {
                setReferenceCounted(false)
                acquire()
            }
            wifiLock = lock
        }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        runCatching {
            val am = getSystemService(android.app.AlarmManager::class.java) ?: return
            val pi = android.app.PendingIntent.getForegroundService(
                applicationContext,
                1,
                Intent(applicationContext, DeviceLinkService::class.java),
                android.app.PendingIntent.FLAG_ONE_SHOT or android.app.PendingIntent.FLAG_IMMUTABLE
            )
            am.set(
                android.app.AlarmManager.ELAPSED_REALTIME,
                android.os.SystemClock.elapsedRealtime() + 500L,
                pi
            )
        }
        super.onTaskRemoved(rootIntent)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_ROTATE_PIN -> openPairingWindow()
            QuickActionHandler.ACTION_STOP_FIND_PHONE -> {
                QuickActionHandler.stopFindPhone(this)
                onStateChanged?.invoke()
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        isRunning = false
        currentPort = 0
        runCatching {
            if (wifiLock?.isHeld == true) wifiLock?.release()
        }
        wifiLock = null
        clipboardSyncManager.stop()
        nsdAdvertiser.unregister()
        QuicTransport.stopServer()
        webcamStreamer.stop()
        isWebcamStreaming = false
        appCastManager.shutdown()
        pairingHandler.removeCallbacks(expirePairing)
        synchronized(pairingLock) { closePairingLocked() }
        acceptExecutor.shutdownNow()
        onStateChanged?.invoke()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun startServer() {
        acceptExecutor.execute {
            try {
                val deviceId = certStore.getOrCreateDeviceId()
                val fpPrefix = certStore.serverFingerprintHex().take(16)
                val (phoneCertDer, keyDer) = certStore.exportIdentityDer()
                val quicPort = QuicTransport.startServer(
                    phoneCertDer,
                    keyDer,
                    StreamAuth.PREFERRED_LINK_PORT,
                    object : QuicTransport.Callback {
                        override fun isPeerPinned(certDer: ByteArray): Boolean =
                            certStore.isClientCertPinned(certDer)

                        override fun onControlMessage(
                            connId: Long,
                            certDer: ByteArray,
                            pairingOnly: Boolean,
                            reqBytes: ByteArray
                        ): ByteArray? {
                            val req = runCatching { Envelope.parseFrom(reqBytes) }.getOrNull()
                                ?: return null
                            if (req.payloadCase == Envelope.PayloadCase.PAIR_REQUEST) {
                                return pairResponse(req, certDer, phoneCertDer, deviceId)
                            }
                            return if (pairingOnly) null else dispatchEnvelope(req, deviceId)
                        }

                        override fun onInputMessage(envBytes: ByteArray) {
                            val req = runCatching { Envelope.parseFrom(envBytes) }.getOrNull() ?: return
                            dispatchEnvelope(req, deviceId)
                        }

                        override fun onAbrFeedback(displayId: Int, data: ByteArray) {}

                        override fun onFileSpec(headerBytes: ByteArray): ByteArray? =
                            com.continuity.app.handoff.FileHandoffManager.incomingFileSpec(headerBytes)

                        override fun onFileIncoming(receiveId: Long, headerBytes: ByteArray): Int =
                            com.continuity.app.handoff.FileHandoffManager.onFileIncoming(
                                this@DeviceLinkService,
                                receiveId,
                                headerBytes
                            )

                        override fun onFileComplete(
                            receiveId: Long,
                            headerBytes: ByteArray,
                            ok: Boolean,
                            error: String
                        ): ByteArray =
                            com.continuity.app.handoff.FileHandoffManager.onFileComplete(
                                this@DeviceLinkService,
                                receiveId,
                                headerBytes,
                                ok,
                                error
                            )

                        override fun onFsMessage(reqBytes: ByteArray): ByteArray =
                            com.continuity.app.vdm.ShizukuTaskManager.handleFsRequest(reqBytes)
                                ?: com.continuity.proto.FsResponse.newBuilder()
                                    .setErrnoCode(13)
                                    .setError("Shizuku service unavailable")
                                    .build()
                                    .toByteArray()
                    }
                )
                currentPort = quicPort
                isRunning = quicPort > 0
                Log.i(TAG, "QUIC server listening on UDP port $quicPort (fp=$fpPrefix)")
                nsdAdvertiser.register(currentPort, deviceId, fpPrefix, quicPort)

                val nm = getSystemService(NotificationManager::class.java)
                nm.notify(NOTIF_ID, buildNotification("QUIC on port $currentPort"))
                onStateChanged?.invoke()
            } catch (e: Exception) {
                Log.e(TAG, "Server error", e)
            }
        }
    }

    private fun pairResponse(
        req: Envelope,
        certDer: ByteArray,
        phoneCertDer: ByteArray,
        deviceId: String
    ): ByteArray {
        val pr = req.pairRequest
        if (pr.version == 2) {
            val response = synchronized(pairingLock) {
                pairV2Locked(pr.proof.toByteArray(), pr.sessionId, certDer, phoneCertDer)
            }
            onStateChanged?.invoke()
            if (response.accepted) response.setDeviceInfo(DeviceStatusProvider.buildDeviceInfo(deviceId))
            return Envelope.newBuilder().setRequestId(req.requestId).setPairResponse(response)
                .build().toByteArray()
        }
        val accepted = synchronized(pairingLock) {
            val pin = currentPin
            if (pin.isEmpty() || SystemClock.elapsedRealtime() >= pairingDeadline) {
                closePairingLocked()
                false
            } else {
                val pinMatches = MessageDigest.isEqual(pin.toByteArray(), pr.pin.toByteArray())
                val certMatches = certDer.isNotEmpty() && certDer.contentEquals(pr.clientCertDer.toByteArray())
                if (pinMatches && certMatches) {
                    certStore.pinClientCert(certDer)
                    closePairingLocked()
                    true
                } else {
                    if (++failedAttempts >= 5) closePairingLocked()
                    false
                }
            }
        }
        onStateChanged?.invoke()
        val response = PairResponse.newBuilder()
            .setAccepted(accepted)
            .setReason(if (accepted) "Paired" else "Pairing rejected")
        if (accepted) response.setDeviceInfo(DeviceStatusProvider.buildDeviceInfo(deviceId))
        return Envelope.newBuilder().setRequestId(req.requestId).setPairResponse(response)
            .build().toByteArray()
    }

    private fun pairV2Locked(
        proof: ByteArray,
        sessionId: String,
        clientCertDer: ByteArray,
        phoneCertDer: ByteArray
    ): PairResponse.Builder {
        if (SystemClock.elapsedRealtime() >= pairingDeadline) closePairingLocked()
        val qr = scannedQr ?: return PairResponse.newBuilder()
            .setRetry(true)
            .setReason("Scan the QR code on the computer")
        // A request for a different QR code (an older or newer one on the computer) is not a
        // failed proof: tell the computer to keep waiting for a rescan.
        if (!MessageDigest.isEqual(qr.sessionId.toByteArray(), sessionId.toByteArray())) {
            return PairResponse.newBuilder()
                .setRetry(true)
                .setReason("This phone scanned a different QR code; scan the current one")
        }

        val fingerprint = MessageDigest.getInstance("SHA-256").digest(clientCertDer)
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(qr.secret, "HmacSHA256"))
        mac.update("continuity-pair-v2/linux".toByteArray(Charsets.US_ASCII))
        mac.update(clientCertDer)
        val expectedProof = mac.doFinal(phoneCertDer)
        val fingerprintMatches = MessageDigest.isEqual(qr.fingerprint, fingerprint)
        val proofMatches = MessageDigest.isEqual(expectedProof, proof)
        if (clientCertDer.isEmpty() || !fingerprintMatches || !proofMatches) {
            if (++failedAttempts >= 5) closePairingLocked()
            return PairResponse.newBuilder().setReason("Pairing rejected")
        }

        mac.update("continuity-pair-v2/phone".toByteArray(Charsets.US_ASCII))
        mac.update(clientCertDer)
        val phoneProof = mac.doFinal(phoneCertDer)
        certStore.pinClientCert(clientCertDer)
        pairedName = qr.name
        closePairingLocked()
        return PairResponse.newBuilder().setAccepted(true).setReason("Paired")
            .setProof(ByteString.copyFrom(phoneProof))
    }

    private fun dispatchEnvelope(req: Envelope, deviceId: String): ByteArray? {
        val respBuilder = Envelope.newBuilder().setRequestId(req.requestId)
        when (req.payloadCase) {
                    Envelope.PayloadCase.CAPABILITIES_REQUEST -> {
                        respBuilder.setCapabilitiesResponse(
                            DeviceStatusProvider.getCapabilities(this, deviceId)
                        )
                    }

                    Envelope.PayloadCase.DEVICE_STATUS_REQUEST -> {
                        respBuilder.setDeviceStatusResponse(
                            DeviceStatusProvider.getDeviceStatus(this, deviceId)
                        )
                    }

                    Envelope.PayloadCase.APP_LIST_REQUEST -> {
                        respBuilder.setAppListResponse(
                            DeviceStatusProvider.getAppList(
                                this,
                                req.appListRequest.includeSystemApps
                            )
                        )
                    }

                    Envelope.PayloadCase.START_APP_REQUEST -> {
                        val r = req.startAppRequest
                        respBuilder.setStartAppResponse(
                            appCastManager.startApp(
                                r.packageName,
                                r.width,
                                r.height,
                                r.dpi,
                                r.fps,
                                r.videoCodec
                            )
                        )
                    }

                    Envelope.PayloadCase.STOP_APP_REQUEST -> {
                        val ok = appCastManager.stopApp(req.stopAppRequest.displayId)
                        respBuilder.setStopAppResponse(
                            StopAppResponse.newBuilder().setOk(ok).build()
                        )
                    }

                    Envelope.PayloadCase.RESIZE_APP_REQUEST -> {
                        val r = req.resizeAppRequest
                        respBuilder.setResizeAppResponse(
                            appCastManager.resizeApp(r.displayId, r.width, r.height, r.dpi)
                        )
                    }

                    Envelope.PayloadCase.TOUCH_EVENT -> {
                        appCastManager.handleTouch(req.touchEvent)
                        return null
                    }

                    Envelope.PayloadCase.KEY_EVENT -> {
                        appCastManager.handleKey(req.keyEvent)
                        return null
                    }

                    Envelope.PayloadCase.SCROLL_EVENT -> {
                        appCastManager.handleScroll(req.scrollEvent)
                        return null
                    }

                    Envelope.PayloadCase.MOUSE_MOVE_EVENT -> {
                        appCastManager.handleMouseMove(req.mouseMoveEvent)
                        return null
                    }

                    Envelope.PayloadCase.MOUSE_BUTTON_EVENT -> {
                        appCastManager.handleMouseButton(req.mouseButtonEvent)
                        return null
                    }

                    Envelope.PayloadCase.FOCUS_DISPLAY_EVENT -> {
                        appCastManager.handleFocusDisplay(req.focusDisplayEvent)
                        return null
                    }

                    Envelope.PayloadCase.CLIPBOARD_UPDATE -> {
                        clipboardSyncManager.applyRemoteClipboard(req.clipboardUpdate)
                    }

                    Envelope.PayloadCase.OPEN_URL_REQUEST -> {
                        if (!UrlHandoffHandler.openUrlOnAndroid(this, req.openUrlRequest.url)) {
                            respBuilder.setError(
                                ErrorResponse.newBuilder()
                                    .setCode(400)
                                    .setMessage("Invalid or unopenable URL")
                                    .build()
                            )
                        }
                    }

                    Envelope.PayloadCase.QUICK_ACTION_REQUEST -> {
                        respBuilder.setQuickActionResponse(
                            QuickActionHandler.handleIncoming(this, req.quickActionRequest)
                        )
                        onStateChanged?.invoke()
                    }

                    Envelope.PayloadCase.START_WEBCAM_REQUEST -> {
                        var fgsType = android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE or
                            android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA
                        if (req.startWebcamRequest.enableMic &&
                            checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) ==
                            android.content.pm.PackageManager.PERMISSION_GRANTED
                        ) {
                            fgsType = fgsType or android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                        }
                        runCatching {
                            startForeground(NOTIF_ID, buildNotification("Phone Webcam Active"), fgsType)
                        }
                        val res = webcamStreamer.start(req.startWebcamRequest)
                        isWebcamStreaming = res.ok
                        if (!res.ok) {
                            runCatching {
                                startForeground(
                                    NOTIF_ID,
                                    buildNotification("QUIC Active · UDP :$currentPort"),
                                    android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
                                )
                            }
                        }
                        respBuilder.setStartWebcamResponse(res)
                        onStateChanged?.invoke()
                    }

                    Envelope.PayloadCase.STOP_WEBCAM_REQUEST -> {
                        val ok = webcamStreamer.stop()
                        isWebcamStreaming = false
                        runCatching {
                            startForeground(
                                NOTIF_ID,
                                buildNotification("QUIC Active · UDP :$currentPort"),
                                android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
                            )
                        }
                        respBuilder.setStopWebcamResponse(
                            com.continuity.proto.StopWebcamResponse.newBuilder().setOk(ok).build()
                        )
                        onStateChanged?.invoke()
                    }

                    Envelope.PayloadCase.SWITCH_CAMERA_LENS_REQUEST -> {
                        respBuilder.setWebcamActionResponse(
                            webcamStreamer.switchLens(req.switchCameraLensRequest.lens)
                        )
                    }

                    Envelope.PayloadCase.SET_TORCH_REQUEST -> {
                        respBuilder.setWebcamActionResponse(
                            webcamStreamer.setTorch(req.setTorchRequest.enabled)
                        )
                    }

                    else -> {
                        respBuilder.setError(
                            ErrorResponse.newBuilder()
                                .setCode(400)
                                .setMessage("Unsupported payload: ${req.payloadCase}")
                                .build()
                        )
                    }
                }

        return respBuilder.build().toByteArray()
    }

    private fun createNotificationChannel() {
        val channel = NotificationChannel(
            CHANNEL_ID,
            "ProjectContinuity DeviceLink",
            NotificationManager.IMPORTANCE_LOW
        )
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    }

    private fun buildNotification(text: String): Notification {
        return Notification.Builder(this, CHANNEL_ID)
            .setContentTitle("ProjectContinuity")
            .setContentText(text)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setOngoing(true)
            .build()
    }
}
