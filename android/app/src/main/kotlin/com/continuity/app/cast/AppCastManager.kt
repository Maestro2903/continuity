package com.continuity.app.cast

import android.app.PendingIntent
import android.companion.CompanionDeviceManager
import android.companion.virtual.VirtualDeviceManager
import android.content.Context
import android.content.Intent
import android.hardware.display.VirtualDisplay
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Bundle
import android.util.Log
import android.view.Surface
import com.continuity.app.vdm.ShizukuTaskManager
import com.continuity.app.vdm.VdmCompat
import com.continuity.proto.FocusDisplayEvent
import com.continuity.proto.KeyEvent
import com.continuity.proto.MouseButtonEvent
import com.continuity.proto.MouseMoveEvent
import com.continuity.proto.ResizeAppResponse
import com.continuity.proto.ScrollEvent
import com.continuity.proto.StartAppResponse
import com.continuity.proto.TouchAction
import com.continuity.proto.TouchEvent
import java.io.DataOutputStream
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

class AppCastManager(private val context: Context) {
    companion object {
        private const val TAG = "AppCastManager"
    }

    init {
        ShizukuTaskManager.init(context)
    }

    private var virtualDevice: Any? = null
    var onVirtualDeviceCreated: ((Any) -> Unit)? = null
    private val sessions = ConcurrentHashMap<Int, CastSession>()
    private val vdmExecutor = Executors.newCachedThreadPool()
    @Volatile private var savedShowIme: Int? = null
    private var wakeLock: android.os.PowerManager.WakeLock? = null

    @Synchronized
    private fun acquireWakeLock() {
        val wl = wakeLock ?: run {
            val pm = context.getSystemService(android.os.PowerManager::class.java) ?: return
            pm.newWakeLock(android.os.PowerManager.PARTIAL_WAKE_LOCK, "ProjectContinuity:AppCast").apply {
                setReferenceCounted(false)
            }.also { wakeLock = it }
        }
        if (!wl.isHeld) {
            wl.acquire(4 * 60 * 60 * 1000L)
        }
    }

    @Synchronized
    private fun releaseWakeLockIfIdle() {
        if (sessions.isNotEmpty()) return
        wakeLock?.let { wl ->
            if (wl.isHeld) {
                runCatching { wl.release() }
            }
        }
    }

    @Synchronized
    private fun ensurePhoneImeEnabled() {
        if (savedShowIme != null) return
        val cur = ShizukuTaskManager.getShowImeWithHardKeyboard()
        if (cur == 0) {
            if (ShizukuTaskManager.setShowImeWithHardKeyboard(1)) {
                savedShowIme = 0
                Log.i(TAG, "Enabled show_ime_with_hard_keyboard=1 during cast so phone keyboard stays usable")
            }
        }
    }

    @Synchronized
    private fun restorePhoneImeIfIdle() {
        if (sessions.isNotEmpty()) return
        val prev = savedShowIme ?: return
        savedShowIme = null
        ShizukuTaskManager.setShowImeWithHardKeyboard(prev)
        Log.i(TAG, "Restored show_ime_with_hard_keyboard=$prev")
    }

    @Synchronized
    private fun ensureVirtualDevice(): Any {
        virtualDevice?.let { return it }
        val cdm = context.getSystemService(CompanionDeviceManager::class.java)
            ?: error("CompanionDeviceManager unavailable")
        val assocs = cdm.myAssociations
        if (assocs.isEmpty()) {
            error("No CompanionDeviceManager association found; run scripts/provision_adb.sh")
        }
        val assocId = assocs.first().id
        val vdm = context.getSystemService(VirtualDeviceManager::class.java)
            ?: error("VirtualDeviceManager unavailable")
        // Match Googlebook (jif.java): block HOME launcher activities on the VirtualDevice so
        // creating a VirtualDisplay does not spawn SecondaryDisplayLauncher or restart the phone's launcher.
        val homeActivities = runCatching {
            val homeIntent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
            context.packageManager.queryIntentActivities(homeIntent, android.content.pm.PackageManager.MATCH_ALL)
                .mapNotNull { ri ->
                    ri.activityInfo?.let { android.content.ComponentName(it.packageName, it.name) }
                }
                .toMutableSet()
                .apply {
                    add(android.content.ComponentName("com.android.launcher3", "com.bbk.launcher2.gms.SecondaryDisplayLauncher"))
                }
        }.getOrDefault(emptySet())
        val vd = VdmCompat.createVirtualDevice(vdm, assocId, "ContinuityVirtualDevice", homeActivities)
        virtualDevice = vd
        Log.i(TAG, "Created VirtualDevice with associationId=$assocId (blockedHome=${homeActivities.size})")
        onVirtualDeviceCreated?.invoke(vd)
        return vd
    }

    private fun systemDisplayMetrics(): Triple<Int, Int, Int> {
        val wm = context.getSystemService(android.view.WindowManager::class.java)
        val bounds = wm?.maximumWindowMetrics?.bounds
        val dm = context.resources.displayMetrics
        val w = bounds?.width() ?: dm.widthPixels
        val h = bounds?.height() ?: dm.heightPixels
        val dpi = context.resources.configuration.densityDpi.takeIf { it > 0 } ?: dm.densityDpi
        return Triple(w, h, dpi)
    }

    private fun align8(v: Int): Int = ((v.coerceAtLeast(320) + 15) / 16) * 16

    fun startApp(
        packageName: String,
        reqWidth: Int,
        reqHeight: Int,
        reqDpi: Int,
        reqFps: Int,
        reqVideoCodec: String = ""
    ): StartAppResponse {
        return try {
            if (!ShizukuTaskManager.hasPermission()) {
                error("Shizuku is required (${ShizukuTaskManager.statusString()}); start Shizuku and grant permission")
            }
            val (sysW, sysH, sysDpi) = systemDisplayMetrics()
            val width = align8(if (reqWidth > 0) reqWidth else sysW)
            val height = align8(if (reqHeight > 0) reqHeight else sysH)
            val dpi = if (reqDpi > 0) reqDpi else sysDpi
            val fps = if (reqFps > 0) reqFps else 60

            val launchIntent = context.packageManager.getLaunchIntentForPackage(packageName)
                ?: return StartAppResponse.newBuilder()
                    .setOk(false)
                    .setError("Package '$packageName' has no launchable activity")
                    .build()

            val appUid = runCatching {
                context.packageManager.getApplicationInfo(packageName, 0).uid
            }.getOrDefault(-1)

            launchIntent.addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_MULTIPLE_TASK
            )

            val vd = ensureVirtualDevice()
            vdmExecutor.execute {
                acquireWakeLock()
                ensurePhoneImeEnabled()
            }
            val mimeType = selectBestMime(reqVideoCodec, width, height)
            val session = CastSession(context, vd, launchIntent, appUid, width, height, dpi, fps, mimeType, vdmExecutor) { did ->
                sessions.remove(did)?.stop()
                restorePhoneImeIfIdle()
                releaseWakeLockIfIdle()
            }
            session.start()
            sessions[session.displayId] = session
            ShizukuTaskManager.setDisplayFullscreen(session.displayId)

            session.launchOrResizeTask(width, height, clearTask = false)

            StartAppResponse.newBuilder()
                .setOk(true)
                .setDisplayId(session.displayId)
                .setStreamPort(session.streamPort)
                .setNegotiatedCodec(mimeType)
                .setAudioPort(session.audioPort)
                .setNegotiatedAudioCodec(session.audioCodecName)
                .setStreamToken(session.streamToken)
                .build()
        } catch (e: Exception) {
            val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
            Log.e(TAG, "startApp($packageName) failed", root)
            StartAppResponse.newBuilder()
                .setOk(false)
                .setError(root.message?.takeIf { it.isNotBlank() } ?: root.javaClass.simpleName)
                .build()
        }
    }

    private fun selectBestMime(requested: String, w: Int, h: Int): String {
        val candidates = if (requested.isNotBlank()) {
            listOf(requested, MediaFormat.MIMETYPE_VIDEO_AVC)
        } else {
            listOf(MediaFormat.MIMETYPE_VIDEO_HEVC, MediaFormat.MIMETYPE_VIDEO_AVC)
        }
        val infos = android.media.MediaCodecList(android.media.MediaCodecList.REGULAR_CODECS).codecInfos
        for (mime in candidates) {
            val hw = infos.firstOrNull { info ->
                info.isEncoder &&
                    info.isHardwareAccelerated &&
                    !info.isSoftwareOnly &&
                    info.supportedTypes.any { it.equals(mime, ignoreCase = true) } &&
                    runCatching {
                        info.getCapabilitiesForType(mime).videoCapabilities?.isSizeSupported(w, h) != false
                    }.getOrDefault(true)
            }
            if (hw != null) return mime
        }
        return MediaFormat.MIMETYPE_VIDEO_AVC
    }

    fun stopApp(displayId: Int): Boolean {
        val session = sessions.remove(displayId) ?: return false
        session.stop()
        restorePhoneImeIfIdle()
        releaseWakeLockIfIdle()
        // Keep VirtualDevice warm across sessions (closed in shutdown()) to avoid ~125ms recreation on next open.
        return true
    }

    fun resizeApp(displayId: Int, reqWidth: Int, reqHeight: Int, reqDpi: Int): ResizeAppResponse {
        val session = sessions[displayId]
            ?: return ResizeAppResponse.newBuilder()
                .setOk(false)
                .setError("No active session for display $displayId")
                .build()
        return try {
            val (_, _, sysDpi) = systemDisplayMetrics()
            val w = align8(reqWidth)
            val h = align8(reqHeight)
            val dpi = if (reqDpi > 0) reqDpi else sysDpi
            val oldId = session.displayId
            val newId = session.resize(w, h, dpi)
            if (newId != oldId) {
                sessions.remove(oldId)
                sessions[newId] = session
            }
            ResizeAppResponse.newBuilder().setOk(true).setDisplayId(newId).build()
        } catch (e: Exception) {
            val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
            Log.e(TAG, "resizeApp($displayId) failed", root)
            ResizeAppResponse.newBuilder()
                .setOk(false)
                .setError(root.message ?: root.javaClass.simpleName)
                .build()
        }
    }

    fun handleTouch(ev: TouchEvent) {
        val session = sessions[ev.displayId] ?: return
        val androidAction = when (ev.action) {
            TouchAction.TOUCH_ACTION_DOWN -> 0   // VirtualTouchEvent.ACTION_DOWN
            TouchAction.TOUCH_ACTION_UP -> 1     // VirtualTouchEvent.ACTION_UP
            TouchAction.TOUCH_ACTION_MOVE -> 2   // VirtualTouchEvent.ACTION_MOVE
            TouchAction.TOUCH_ACTION_CANCEL -> 3 // VirtualTouchEvent.ACTION_CANCEL
            else -> return
        }
        session.sendTouch(ev.pointerId, androidAction, ev.x, ev.y, ev.pressure)
    }

    fun handleKey(ev: KeyEvent) {
        val session = sessions[ev.displayId] ?: return
        session.sendKey(ev.keyCode, ev.down)
    }

    fun handleScroll(ev: ScrollEvent) {
        val session = sessions[ev.displayId] ?: return
        session.sendScroll(ev.xAxis, ev.yAxis)
    }

    fun handleMouseMove(ev: MouseMoveEvent) {
        val session = sessions[ev.displayId] ?: return
        session.sendMouseMove(ev.dx, ev.dy)
    }

    fun handleMouseButton(ev: MouseButtonEvent) {
        val session = sessions[ev.displayId] ?: return
        session.sendMouseButton(ev.buttonCode, ev.down)
    }

    fun handleFocusDisplay(ev: FocusDisplayEvent) {
        ShizukuTaskManager.focusDisplay(ev.displayId)
    }

    fun shutdown() {
        sessions.values.forEach { it.stop() }
        sessions.clear()
        restorePhoneImeIfIdle()
        releaseWakeLockIfIdle()
        sessions.clear()
        virtualDevice?.let {
            try {
                VdmCompat.closeVirtualDevice(it)
            } catch (_: Exception) {
            }
        }
        virtualDevice = null
        vdmExecutor.shutdownNow()
    }

    private class CastSession(
        private val context: Context,
        private val virtualDevice: Any,
        private val launchIntent: Intent,
        private val appUid: Int,
        @Volatile private var width: Int,
        @Volatile private var height: Int,
        @Volatile private var dpi: Int,
        private val fps: Int,
        private val mimeType: String,
        private val executor: java.util.concurrent.Executor,
        private val onClosed: (Int) -> Unit
    ) {
        private val running = AtomicBoolean(false)
        private val encodeGen = AtomicInteger(0)
        private val resizeLock = Any()
        private var codec: MediaCodec? = null
        private var inputSurface: Surface? = null
        private var virtualDisplay: VirtualDisplay? = null
        @Volatile private var touchscreen: Any? = null
        @Volatile private var keyboard: Any? = null
        @Volatile private var mouse: Any? = null
        @Volatile private var activityListener: Any? = null
        private val sawTopActivity = AtomicBoolean(false)
        private val surfaceAttached = AtomicBoolean(false)
        private var serverSocket: ServerSocket? = null
        private var audioServerSocket: ServerSocket? = null
        @Volatile private var virtualAudioDevice: Any? = null
        @Volatile private var audioCapture: Any? = null
        @Volatile private var audioPipeFd: android.os.ParcelFileDescriptor? = null
        @Volatile private var audioEncoder: MediaCodec? = null
        val streamToken: String = com.continuity.app.link.StreamAuth.generateToken()

        @Volatile
        private var clientOut: DataOutputStream? = null
        @Volatile
        private var clientSocket: Socket? = null
        @Volatile
        private var audioClientOut: DataOutputStream? = null
        @Volatile
        private var audioClientSocket: Socket? = null
        @Volatile
        private var codecConfig: ByteArray? = null
        @Volatile
        private var lastKeyFrame: ByteArray? = null

        @Volatile private var minBitrate: Int = 800_000
        @Volatile private var maxBitrate: Int = 14_000_000
        @Volatile private var currentBitrate: Int = 6_000_000
        @Volatile private var lastBitrateChangeMs: Long = 0L
        @Volatile private var lastBitrateIncreaseMs: Long = 0L

        var displayId: Int = -1
            private set
        var streamPort: Int = 0
            private set
        var audioPort: Int = 0
            private set
        var audioCodecName: String = ""
            private set

        private fun findBestEncoderName(w: Int, h: Int): String? {
            val infos = android.media.MediaCodecList(android.media.MediaCodecList.REGULAR_CODECS).codecInfos
            val matching = infos.filter { info ->
                info.isEncoder && info.supportedTypes.any { it.equals(mimeType, ignoreCase = true) }
            }
            val supportedHw = matching.filter { info ->
                info.isHardwareAccelerated && !info.isSoftwareOnly &&
                    runCatching {
                        info.getCapabilitiesForType(mimeType).videoCapabilities?.isSizeSupported(w, h) != false
                    }.getOrDefault(true)
            }
            // Prefer modern Codec 2.0 (c2.*) hardware encoders over legacy OMX wrappers for faster init & low-latency keys.
            val bestHw = supportedHw.firstOrNull { it.name.startsWith("c2.", ignoreCase = true) }
                ?: supportedHw.firstOrNull()
            return (bestHw ?: matching.firstOrNull())?.name
        }

        private fun computeBitrateBounds(w: Int, h: Int): Triple<Int, Int, Int> {
            val pixels = w.toLong() * h.toLong()
            val codecScale = if (mimeType.equals(MediaFormat.MIMETYPE_VIDEO_HEVC, ignoreCase = true)) 0.72 else 1.0
            val initial = (pixels * 4.2 * codecScale).toInt().coerceIn(2_000_000, 12_000_000)
            val minB = 800_000
            val maxB = (initial * 1.75).toInt().coerceIn(4_000_000, 18_000_000)
            return Triple(minB, initial, maxB)
        }

        private fun applyBitrate(targetBps: Int, requestSync: Boolean = false) {
            val clamped = targetBps.coerceIn(minBitrate, maxBitrate)
            val now = android.os.SystemClock.elapsedRealtime()
            val cur = currentBitrate.coerceAtLeast(1)
            val relDelta = kotlin.math.abs(clamped - cur) / cur.toFloat()
            val cooldownOk = (now - lastBitrateChangeMs) >= 250L
            if (!requestSync && (!cooldownOk || relDelta < 0.12f)) {
                return
            }
            val mc = codec ?: return
            try {
                val bundle = Bundle()
                if (requestSync || relDelta >= 0.12f) {
                    bundle.putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, clamped)
                    currentBitrate = clamped
                    lastBitrateChangeMs = now
                    if (clamped > cur) {
                        lastBitrateIncreaseMs = now
                    }
                }
                if (requestSync) {
                    bundle.putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
                }
                mc.setParameters(bundle)
                Log.d(TAG, "ABR display=$displayId bitrate=${currentBitrate / 1000}kbps sync=$requestSync")
            } catch (e: Exception) {
                Log.w(TAG, "applyBitrate failed: ${e.message}")
            }
        }

        private fun createEncoder(w: Int, h: Int): Pair<MediaCodec, Surface> {
            val encodeFps = if (fps > 0) fps else 60
            val (minB, initB, maxB) = computeBitrateBounds(w, h)
            minBitrate = minB
            maxBitrate = maxB
            currentBitrate = initB
            val bestName = findBestEncoderName(w, h)
            val mc = if (bestName != null) {
                MediaCodec.createByCodecName(bestName)
            } else {
                MediaCodec.createEncoderByType(mimeType)
            }
            val codecName = try { mc.name.lowercase() } catch (_: Exception) { "" }
            val format = MediaFormat.createVideoFormat(mimeType, w, h).apply {
                setInteger(
                    MediaFormat.KEY_COLOR_FORMAT,
                    MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface
                )
                setInteger(MediaFormat.KEY_BIT_RATE, initB)
                setInteger(MediaFormat.KEY_FRAME_RATE, encodeFps)
                setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 15)
                if (mimeType.equals(MediaFormat.MIMETYPE_VIDEO_AVC, ignoreCase = true)) {
                    setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline)
                    setInteger(MediaFormat.KEY_LEVEL, MediaCodecInfo.CodecProfileLevel.AVCLevel41)
                }
                setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000L)
                // Low-latency encoder configuration (matches Googlebook / multidevicesync).
                try {
                    setInteger(MediaFormat.KEY_BITRATE_MODE, MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR)
                    setInteger(MediaFormat.KEY_OPERATING_RATE, Short.MAX_VALUE.toInt())
                    setInteger(MediaFormat.KEY_PRIORITY, 0)
                    setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
                    setInteger(MediaFormat.KEY_LATENCY, 0)
                    if (mimeType.equals(MediaFormat.MIMETYPE_VIDEO_AVC, ignoreCase = true)) {
                        setInteger("intra-refresh-period", 30)
                        setInteger("prepend-sps-pps-to-idr-frames", 1)
                    }
                    if (codecName.startsWith("c2.qcom.") || codecName.startsWith("c2.qti.") ||
                        codecName.contains(".qcom.") || codecName.contains(".qti.")
                    ) {
                        setInteger("vendor.qti-ext-enc-low-latency.enable", 1)
                    } else if (codecName.startsWith("c2.sec.") || codecName.contains(".sec.")) {
                        setInteger("vendor.sec-ext-enc.low-latency.enable", 1)
                    } else if (codecName.startsWith("c2.mtk.") || codecName.contains(".mtk.")) {
                        setInteger("vendor.mtk.ext.venc.low-latency.enable", 1)
                    }
                } catch (_: Exception) {
                }
            }

            mc.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            val surface = mc.createInputSurface()
            mc.start()
            Log.i(TAG, "Encoder selected: $codecName ($mimeType ${w}x$h)")
            return mc to surface
        }

        fun start() {
            val (mc, surface) = createEncoder(width, height)
            codec = mc
            inputSurface = surface
            streamPort = 1

            val vd = VdmCompat.createVirtualDisplay(
                virtualDevice,
                "ContinuityCast",
                width,
                height,
                dpi,
                null,
                executor,
                fps
            )
            virtualDisplay = vd
            displayId = vd.display.displayId

            touchscreen = VdmCompat.createVirtualTouchscreen(
                virtualDevice,
                displayId,
                width,
                height,
                "continuity-touch-$displayId-0"
            )
            keyboard = VdmCompat.createVirtualKeyboard(
                virtualDevice,
                displayId,
                "AppCast keyboard ($displayId)"
            )
            mouse = VdmCompat.createVirtualMouse(
                virtualDevice,
                displayId,
                "continuity-mouse-$displayId-0"
            )

            running.set(true)
            activityListener = VdmCompat.addActivityListener(
                virtualDevice,
                executor,
                displayId,
                onTopActivity = { cn ->
                    if (sawTopActivity.get() && running.get() && cn != null &&
                        (cn.packageName == "android" || cn.className.contains("BlockedApp", ignoreCase = true))
                    ) {
                        Log.i(TAG, "ActivityListener blocked home ($cn) on displayId=$displayId; stopping CastSession")
                        detachSurface()
                        onClosed(displayId)
                    } else if (cn != null && cn.packageName != "android" && !cn.className.contains("BlockedApp", ignoreCase = true)) {
                        sawTopActivity.set(true)
                        attachSurfaceOnce()
                    }
                },
                onDisplayEmpty = {
                    if (sawTopActivity.get() && running.get()) {
                        Log.i(TAG, "ActivityListener onDisplayEmpty(displayId=$displayId); stopping CastSession")
                        detachSurface()
                        onClosed(displayId)
                    }
                }
            )
            val gen = encodeGen.incrementAndGet()
            Thread({ encodeLoop(mc, gen) }, "CastEncode-$displayId-$gen").start()
            Thread({ taskWatchLoop() }, "CastWatch-$displayId").start()
            com.continuity.app.link.QuicTransport.registerAbrHandler(displayId) { fb ->
                if (fb.size >= 12) {
                    val bb = java.nio.ByteBuffer.wrap(fb).order(java.nio.ByteOrder.BIG_ENDIAN)
                    handleAbrFeedback(
                        bb.get().toInt() and 0xFF,
                        bb.get().toInt() and 0xFF,
                        bb.short.toInt() and 0xFFFF,
                        bb.int,
                        bb.int
                    )
                }
            }
            startAudioPipeline(vd)
            Log.i(TAG, "CastSession started: displayId=$displayId port=$streamPort audioPort=$audioPort ($audioCodecName) (${width}x$height@$fps, ${currentBitrate / 1000}kbps)")
        }

        private fun startAudioPipeline(vd: VirtualDisplay) {
            try {
                audioPort = 1
                val hasOpus = runCatching {
                    android.media.MediaCodecList(android.media.MediaCodecList.REGULAR_CODECS).codecInfos.any {
                        it.isEncoder && it.supportedTypes.any { t -> t.equals(MediaFormat.MIMETYPE_AUDIO_OPUS, true) }
                    }
                }.getOrDefault(false)
                audioCodecName = if (hasOpus) MediaFormat.MIMETYPE_AUDIO_OPUS else "audio/raw"
                val qHdr = java.nio.ByteBuffer.allocate(10).order(java.nio.ByteOrder.BIG_ENDIAN).apply {
                    put(if (hasOpus) byteArrayOf('O'.code.toByte(), 'P'.code.toByte(), 'U'.code.toByte(), 'S'.code.toByte()) else byteArrayOf('P'.code.toByte(), 'C'.code.toByte(), 'M'.code.toByte(), '0'.code.toByte()))
                    putInt(48000)
                    putShort(2)
                }.array()
                com.continuity.app.link.QuicTransport.setAudioHeader(displayId, qHdr)

                Thread({
                    if (!running.get()) return@Thread
                    val opusEnc = if (hasOpus) {
                        try {
                            val fmt = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_OPUS, 48000, 2).apply {
                                setInteger(MediaFormat.KEY_BIT_RATE, 128_000)
                                setInteger("complexity", 8)
                            }
                            MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_OPUS).apply {
                                configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                                start()
                            }
                        } catch (e: Exception) {
                            Log.w(TAG, "Opus encoder unavailable, falling back to PCM: ${e.message}")
                            null
                        }
                    } else null
                    audioEncoder = opusEnc

                    val pfd = if (appUid > 0) {
                        ShizukuTaskManager.startAudioCapture(appUid, 48000, 2)
                    } else null
                    if (pfd != null) {
                        audioPipeFd = pfd
                        Log.i(TAG, "Shizuku AudioPolicy capture started (uid=$appUid)")
                        audioPipeLoop(pfd, opusEnc)
                    } else {
                        Log.w(TAG, "Shizuku startAudioCapture unavailable, trying VirtualAudioDevice")
                        try {
                            val vad = VdmCompat.createVirtualAudioDevice(virtualDevice, vd, null)
                            val ac = VdmCompat.startAudioCapture(vad, 48000, 2)
                            virtualAudioDevice = vad
                            audioCapture = ac
                            audioCaptureLoop(ac, opusEnc)
                        } catch (e: Exception) {
                            val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
                            Log.w(TAG, "VirtualAudioDevice unavailable: ${root.javaClass.simpleName}: ${root.message}")
                        }
                    }
                }, "CastAudioCap-$displayId").start()
            } catch (e: Exception) {
                val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
                Log.w(TAG, "Audio pipeline unavailable (video-only): ${root.javaClass.simpleName}: ${root.message}")
                audioPort = 0
                audioCodecName = ""
            }
        }

        private fun audioAcceptLoop(ss: ServerSocket) {
            while (running.get() && !ss.isClosed) {
                try {
                    val sock = ss.accept()
                    sock.tcpNoDelay = true
                    if (!com.continuity.app.link.StreamAuth.verifyClientToken(sock, streamToken)) {
                        runCatching { sock.close() }
                        continue
                    }
                    try {
                        audioClientSocket?.close()
                    } catch (_: Exception) {
                    }
                    audioClientSocket = sock
                    val out = DataOutputStream(sock.getOutputStream())
                    synchronized(out) {
                        val tag = if (audioCodecName == MediaFormat.MIMETYPE_AUDIO_OPUS) {
                            byteArrayOf('O'.code.toByte(), 'P'.code.toByte(), 'U'.code.toByte(), 'S'.code.toByte())
                        } else {
                            byteArrayOf('P'.code.toByte(), 'C'.code.toByte(), 'M'.code.toByte(), '0'.code.toByte())
                        }
                        out.write(tag)
                        out.writeInt(48000)
                        out.writeShort(2)
                        out.flush()
                    }
                    audioClientOut = out
                    Log.e(TAG, "Audio client connected on displayId=$displayId ($audioCodecName)")
                } catch (_: Exception) {
                    break
                }
            }
        }

        private fun audioPipeLoop(pfd: android.os.ParcelFileDescriptor, opusEnc: MediaCodec?) {
            val input = android.os.ParcelFileDescriptor.AutoCloseInputStream(pfd)
            val pcm = ByteArray(1920)
            val info = MediaCodec.BufferInfo()
            var totalSamples = 0L
            val basePtsUs = System.nanoTime() / 1000L

            while (running.get()) {
                var off = 0
                while (off < pcm.size && running.get()) {
                    val n = try {
                        input.read(pcm, off, pcm.size - off)
                    } catch (_: Exception) {
                        -1
                    }
                    if (n <= 0) {
                        off = -1
                        break
                    }
                    off += n
                }
                if (off <= 0) break

                if (opusEnc == null) {
                    val out = audioClientOut ?: continue
                    try {
                        synchronized(out) {
                            out.writeInt(off)
                            out.write(pcm, 0, off)
                            out.flush()
                        }
                    } catch (_: Exception) {
                        audioClientOut = null
                    }
                    continue
                }

                try {
                    val inIdx = opusEnc.dequeueInputBuffer(10_000L)
                    if (inIdx >= 0) {
                        val inBuf = opusEnc.getInputBuffer(inIdx)
                        if (inBuf != null) {
                            inBuf.clear()
                            val n = minOf(off, inBuf.remaining())
                            inBuf.put(pcm, 0, n)
                            val ptsUs = basePtsUs + (totalSamples * 1_000_000L) / 48_000L
                            totalSamples += (n / 4).toLong()
                            opusEnc.queueInputBuffer(inIdx, 0, n, ptsUs, 0)
                        } else {
                            opusEnc.queueInputBuffer(inIdx, 0, 0, 0L, 0)
                        }
                    }
                    var outIdx = opusEnc.dequeueOutputBuffer(info, 0L)
                    while (outIdx >= 0 && running.get()) {
                        val outBuf = opusEnc.getOutputBuffer(outIdx)
                        val isConfig = (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0
                        if (!isConfig && info.size > 0 && outBuf != null) {
                            if (outBuf.isDirect) {
                                com.continuity.app.link.QuicTransport.sendAudioDirect(displayId, outBuf, info.offset, info.size)
                            }
                            audioClientOut?.let { out ->
                                val packet = ByteArray(info.size)
                                outBuf.position(info.offset)
                                outBuf.limit(info.offset + info.size)
                                outBuf.get(packet)
                                try {
                                    synchronized(out) {
                                        out.writeInt(packet.size)
                                        out.write(packet)
                                        out.flush()
                                    }
                                } catch (_: Exception) {
                                    audioClientOut = null
                                }
                            }
                        }
                        opusEnc.releaseOutputBuffer(outIdx, false)
                        outIdx = opusEnc.dequeueOutputBuffer(info, 0L)
                    }
                } catch (_: Exception) {
                    break
                }
            }
            try { input.close() } catch (_: Exception) {}
        }

        private fun audioCaptureLoop(ac: Any, opusEnc: MediaCodec?) {
            try {
                android.os.Process.setThreadPriority(android.os.Process.THREAD_PRIORITY_URGENT_AUDIO)
            } catch (_: Exception) {
            }
            try {
                VdmCompat.startAudioCaptureRecording(ac)
            } catch (e: Exception) {
                Log.w(TAG, "startAudioCaptureRecording failed: ${e.message}")
                return
            }
            // 10ms @ 48kHz 16-bit stereo = 1920 bytes (Opus accepts 10ms/20ms frames cleanly).
            val pcmBuf = java.nio.ByteBuffer.allocateDirect(1920)
            val info = MediaCodec.BufferInfo()
            var totalSamples = 0L
            val basePtsUs = System.nanoTime() / 1000L

            while (running.get()) {
                pcmBuf.clear()
                val readBytes = try {
                    VdmCompat.readAudioCaptureNonBlocking(ac, pcmBuf, pcmBuf.capacity())
                } catch (_: NoSuchMethodException) {
                    VdmCompat.readAudioCapture(ac, pcmBuf, pcmBuf.capacity())
                } catch (_: Exception) {
                    break
                }
                if (readBytes <= 0) {
                    if (readBytes < 0) break
                    try { Thread.sleep(10) } catch (_: InterruptedException) { break }
                    continue
                }
                pcmBuf.position(0)
                pcmBuf.limit(readBytes)

                if (opusEnc == null) {
                    val out = audioClientOut ?: continue
                    val raw = ByteArray(readBytes)
                    pcmBuf.get(raw)
                    try {
                        synchronized(out) {
                            out.writeInt(raw.size)
                            out.write(raw)
                            out.flush()
                        }
                    } catch (_: Exception) {
                        audioClientOut = null
                    }
                    continue
                }

                try {
                    val inIdx = opusEnc.dequeueInputBuffer(10_000L)
                    if (inIdx >= 0) {
                        val inBuf = opusEnc.getInputBuffer(inIdx)
                        if (inBuf != null) {
                            inBuf.clear()
                            val n = minOf(readBytes, inBuf.remaining())
                            pcmBuf.limit(n)
                            inBuf.put(pcmBuf)
                            val ptsUs = basePtsUs + (totalSamples * 1_000_000L) / 48_000L
                            totalSamples += (n / 4).toLong()
                            opusEnc.queueInputBuffer(inIdx, 0, n, ptsUs, 0)
                        } else {
                            opusEnc.queueInputBuffer(inIdx, 0, 0, 0L, 0)
                        }
                    }
                    var outIdx = opusEnc.dequeueOutputBuffer(info, 0L)
                    while (outIdx >= 0 && running.get()) {
                        val outBuf = opusEnc.getOutputBuffer(outIdx)
                        val isConfig = (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0
                        if (!isConfig && info.size > 0 && outBuf != null) {
                            if (outBuf.isDirect) {
                                com.continuity.app.link.QuicTransport.sendAudioDirect(displayId, outBuf, info.offset, info.size)
                            }
                            audioClientOut?.let { out ->
                                val packet = ByteArray(info.size)
                                outBuf.position(info.offset)
                                outBuf.limit(info.offset + info.size)
                                outBuf.get(packet)
                                try {
                                    synchronized(out) {
                                        out.writeInt(packet.size)
                                        out.write(packet)
                                        out.flush()
                                    }
                                } catch (_: Exception) {
                                    audioClientOut = null
                                }
                            }
                        }
                        opusEnc.releaseOutputBuffer(outIdx, false)
                        outIdx = opusEnc.dequeueOutputBuffer(info, 0L)
                    }
                } catch (_: Exception) {
                    break
                }
            }
        }

        private fun taskWatchLoop() {
            var sawTask = false
            var emptyCount = 0
            while (running.get()) {
                try {
                    Thread.sleep(300)
                } catch (_: InterruptedException) {
                    break
                }
                if (!running.get()) break
                val hasTasks = ShizukuTaskManager.hasTasksOnDisplay(displayId)
                if (hasTasks) {
                    sawTask = true
                    emptyCount = 0
                } else if (sawTask) {
                    emptyCount++
                    if (emptyCount >= 2) {
                        Log.i(TAG, "Task closed on displayId=$displayId; stopping CastSession")
                        onClosed(displayId)
                        break
                    }
                }
            }
        }

        fun resize(newW: Int, newH: Int, newDpi: Int): Int {
            synchronized(resizeLock) {
                if (!running.get()) return displayId
                if (newW == width && newH == height && newDpi == dpi) return displayId
                val t0 = android.os.SystemClock.elapsedRealtime()

                val gen = encodeGen.incrementAndGet()
                val oldMc = codec
                val oldSurface = inputSurface
                val oldTouch = touchscreen
                val vd = virtualDisplay ?: error("VirtualDisplay not active")

                check(ShizukuTaskManager.hasPermission()) {
                    "Shizuku permission required (${ShizukuTaskManager.statusString()})"
                }

                val (newMc, newSurface) = createEncoder(newW, newH)
                codecConfig = null
                lastKeyFrame = null
                codec = newMc
                inputSurface = newSurface

                vd.setSurface(newSurface)
                vd.resize(newW, newH, newDpi)
                check(ShizukuTaskManager.resizeDisplayTask(displayId, newW, newH)) {
                    "Shizuku resizeDisplayTask failed for displayId=$displayId"
                }

                width = newW
                height = newH
                dpi = newDpi
                touchscreen = VdmCompat.createVirtualTouchscreen(
                    virtualDevice,
                    displayId,
                    newW,
                    newH,
                    "continuity-touch-$displayId-$gen"
                )
                oldTouch?.let { VdmCompat.closeInputDevice(it) }
                try {
                    oldMc?.stop()
                    oldMc?.release()
                } catch (_: Exception) {
                }
                try {
                    oldSurface?.release()
                } catch (_: Exception) {
                }

                Thread({ encodeLoop(newMc, gen) }, "CastEncode-$displayId-$gen").start()
                val dt = android.os.SystemClock.elapsedRealtime() - t0
                Log.i(TAG, "CastSession resized in-place via Shizuku in ${dt}ms: displayId=$displayId -> ${newW}x$newH@${newDpi}dpi")
                return displayId
            }
        }

        fun launchOrResizeTask(w: Int, h: Int, clearTask: Boolean) {
            val intent = Intent(launchIntent).apply {
                if (clearTask) {
                    flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_MULTIPLE_TASK
                } else {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                }
            }
            val opts = android.app.ActivityOptions.makeBasic().apply {
                setLaunchDisplayId(displayId)
                setLaunchBounds(android.graphics.Rect(0, 0, w, h))
            }
            val pi = PendingIntent.getActivity(
                context,
                displayId,
                intent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                opts.toBundle()
            )
            VdmCompat.launchPendingIntent(virtualDevice, displayId, pi, executor) { status ->
                Log.i(TAG, "launchOrResizeTask(display=$displayId, ${w}x$h) -> status=$status")
                if (status == 0) {
                    ShizukuTaskManager.resizeDisplayTask(displayId, w, h)
                    attachSurfaceOnce()
                }
            }
        }

        private fun acceptLoop(ss: ServerSocket) {
            while (running.get() && !ss.isClosed) {
                try {
                    val sock = ss.accept()
                    sock.tcpNoDelay = true
                    if (!com.continuity.app.link.StreamAuth.verifyClientToken(sock, streamToken)) {
                        runCatching { sock.close() }
                        continue
                    }
                    try {
                        clientSocket?.close()
                    } catch (_: Exception) {
                    }
                    clientSocket = sock
                    val out = DataOutputStream(sock.getOutputStream())
                    synchronized(out) {
                        codecConfig?.let { cfg ->
                            out.writeInt(cfg.size)
                            out.write(cfg)
                        }
                        lastKeyFrame?.let { kf ->
                            out.writeInt(kf.size)
                            out.write(kf)
                        }
                        out.flush()
                    }
                    clientOut = out
                    Thread({ feedbackReadLoop(sock) }, "CastAbr-$displayId").start()
                    val params = Bundle().apply {
                        putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
                    }
                    codec?.setParameters(params)
                    Log.i(TAG, "Stream client connected on displayId=$displayId")
                } catch (_: Exception) {
                    break
                }
            }
        }

        private fun handleAbrFeedback(msgType: Int, flags: Int, decodeQueueMs: Int, recvBps: Int, rxFpsX10: Int) {
            if (msgType != 1 && msgType != 2) return
            val reqKeyframe = msgType == 2 || (flags and 0x01) != 0
            val congested = (flags and 0x02) != 0 || decodeQueueMs > 40
            if (reqKeyframe) {
                val dipped = minOf(currentBitrate, 2_000_000)
                applyBitrate(dipped, requestSync = true)
                return
            }
            if (congested) {
                applyBitrate((currentBitrate * 0.75f).toInt(), requestSync = false)
            } else {
                val now = android.os.SystemClock.elapsedRealtime()
                if (now - lastBitrateIncreaseMs >= 1000L && decodeQueueMs < 15 && (recvBps > 0 || rxFpsX10 > 0)) {
                    applyBitrate((currentBitrate * 1.14f + 200_000f).toInt(), requestSync = false)
                }
            }
        }

        private fun feedbackReadLoop(sock: Socket) {
            try {
                val input = java.io.DataInputStream(sock.getInputStream())
                while (running.get() && !sock.isClosed && clientSocket === sock) {
                    val msgType = input.readByte().toInt() and 0xFF
                    val flags = input.readByte().toInt() and 0xFF
                    val decodeQueueMs = input.readShort().toInt() and 0xFFFF
                    val recvBps = input.readInt()
                    val rxFpsX10 = input.readInt()
                    handleAbrFeedback(msgType, flags, decodeQueueMs, recvBps, rxFpsX10)
                }
            } catch (_: Exception) {
            }
        }

        private fun encodeLoop(mc: MediaCodec, gen: Int) {
            try {
                android.os.Process.setThreadPriority(-10)
            } catch (_: Exception) {
            }
            val targetPeriodNs = 1_000_000_000L / (if (fps > 0) fps else 60)
            val perfSession = if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
                runCatching {
                    val phm = context.getSystemService(android.os.PerformanceHintManager::class.java)
                    phm?.createHintSession(intArrayOf(android.os.Process.myTid()), targetPeriodNs)
                }.getOrNull()
            } else null

            val info = MediaCodec.BufferInfo()
            try {
                while (running.get() && encodeGen.get() == gen) {
                    val idx = try {
                        mc.dequeueOutputBuffer(info, 10_000)
                    } catch (_: Exception) {
                        break
                    }
                    if (idx >= 0) {
                        val tFrame0 = System.nanoTime()
                        val buf = mc.getOutputBuffer(idx)
                        if (buf != null && info.size > 0) {
                            val size = info.size
                            val isConfig = (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0
                            if (buf.isDirect) {
                                com.continuity.app.link.QuicTransport.sendVideoDirect(displayId, buf, info.offset, size, isConfig)
                            } else {
                                val arr = ByteArray(size)
                                buf.position(info.offset)
                                buf.limit(info.offset + size)
                                buf.get(arr, 0, size)
                                com.continuity.app.link.QuicTransport.sendVideoBytes(displayId, arr, isConfig)
                            }
                        }
                        mc.releaseOutputBuffer(idx, false)
                        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
                            val workNs = (System.nanoTime() - tFrame0).coerceAtLeast(100_000L)
                            runCatching { perfSession?.reportActualWorkDuration(workNs) }
                        }
                    }
                }
            } finally {
                if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
                    runCatching { perfSession?.close() }
                }
            }
        }

        fun sendTouch(pointerId: Int, action: Int, x: Float, y: Float, pressure: Float) {
            touchscreen?.let { ts ->
                try {
                    VdmCompat.sendTouchEvent(ts, pointerId, action, x, y, pressure)
                } catch (e: Exception) {
                    val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
                    Log.w(TAG, "sendTouch failed: ${root.javaClass.simpleName}: ${root.message}")
                }
            }
        }

        fun sendKey(keyCode: Int, down: Boolean) {
            keyboard?.let { kb ->
                try {
                    VdmCompat.sendKeyEvent(kb, keyCode, down)
                } catch (e: Exception) {
                    val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
                    Log.w(TAG, "sendKey failed: ${root.javaClass.simpleName}: ${root.message}")
                }
            }
        }

        fun sendScroll(xAxis: Float, yAxis: Float) {
            mouse?.let { m ->
                try {
                    VdmCompat.sendScrollEvent(m, xAxis, yAxis)
                } catch (e: Exception) {
                    val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
                    Log.w(TAG, "sendScroll failed: ${root.javaClass.simpleName}: ${root.message}")
                }
            }
        }

        fun sendMouseMove(x: Float, y: Float) {
            mouse?.let { m ->
                try {
                    VdmCompat.sendMouseTo(m, x, y)
                } catch (e: Exception) {
                    val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
                    Log.w(TAG, "sendMouseMove failed: ${root.javaClass.simpleName}: ${root.message}")
                }
            }
        }

        fun sendMouseButton(buttonCode: Int, down: Boolean) {
            mouse?.let { m ->
                try {
                    VdmCompat.sendMouseButtonEvent(m, buttonCode, down)
                } catch (e: Exception) {
                    val root = if (e is java.lang.reflect.InvocationTargetException) e.cause ?: e else e
                    Log.w(TAG, "sendMouseButton failed: ${root.javaClass.simpleName}: ${root.message}")
                }
            }
        }

        private fun attachSurfaceOnce() {
            if (running.get() && surfaceAttached.compareAndSet(false, true)) {
                try {
                    virtualDisplay?.setSurface(inputSurface)
                } catch (_: Exception) {
                }
            }
        }

        private fun detachSurface() {
            try {
                virtualDisplay?.setSurface(null)
            } catch (_: Exception) {
            }
        }

        fun stop() {
            if (!running.getAndSet(false)) return
            com.continuity.app.link.QuicTransport.clearMediaSession(displayId)
            detachSurface()
            VdmCompat.removeActivityListener(virtualDevice, activityListener)
            activityListener = null
            try {
                serverSocket?.close()
            } catch (_: Exception) {
            }
            try {
                clientSocket?.close()
            } catch (_: Exception) {
            }
            try {
                audioServerSocket?.close()
            } catch (_: Exception) {
            }
            try {
                audioClientSocket?.close()
            } catch (_: Exception) {
            }
            ShizukuTaskManager.stopAudioCapture()
            try {
                audioPipeFd?.close()
            } catch (_: Exception) {
            }
            audioPipeFd = null
            audioCapture?.let { VdmCompat.stopAudioCapture(it) }
            audioCapture = null
            virtualAudioDevice?.let { VdmCompat.closeVirtualAudioDevice(it) }
            virtualAudioDevice = null
            try {
                audioEncoder?.stop()
                audioEncoder?.release()
            } catch (_: Exception) {
            }
            audioEncoder = null
            touchscreen?.let { VdmCompat.closeInputDevice(it) }
            keyboard?.let { VdmCompat.closeInputDevice(it) }
            mouse?.let { VdmCompat.closeInputDevice(it) }
            try {
                virtualDisplay?.release()
            } catch (_: Exception) {
            }
            try {
                codec?.stop()
                codec?.release()
            } catch (_: Exception) {
            }
            try {
                inputSurface?.release()
            } catch (_: Exception) {
            }
            Log.i(TAG, "CastSession stopped: displayId=$displayId")
        }
    }
}
