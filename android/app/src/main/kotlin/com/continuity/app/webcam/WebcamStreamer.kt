package com.continuity.app.webcam

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.media.MediaRecorder
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.util.Range
import android.util.Size
import android.view.Surface
import com.continuity.app.link.QuicTransport
import com.continuity.proto.CameraLens
import com.continuity.proto.StartWebcamRequest
import com.continuity.proto.StartWebcamResponse
import com.continuity.proto.WebcamActionResponse
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.abs

class WebcamStreamer(private val context: Context) {
    companion object {
        private const val TAG = "WebcamStreamer"
        private const val MIME_AVC = "video/avc"
        private const val MIME_HEVC = "video/hevc"
        private const val MIN_BITRATE = 800_000
        private const val INIT_BITRATE = 3_000_000
        private const val MAX_BITRATE = 6_000_000
    }

    @Volatile
    var isStreaming: Boolean = false
        private set

    @Volatile
    var currentLens: CameraLens = CameraLens.CAMERA_LENS_BACK
        private set

    @Volatile
    var torchEnabled: Boolean = false
        private set

    private val lock = Any()
    private var cameraThread: HandlerThread? = null
    private var cameraHandler: Handler? = null
    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var mediaCodec: MediaCodec? = null
    private var inputSurface: Surface? = null
    private var encoderThread: Thread? = null
    private var micThread: Thread? = null
    private var audioRecord: AudioRecord? = null

    private var activeWidth = 1280
    private var activeHeight = 720
    private var activeFps = 30
    private var activeMic = false
    private var activeMime = MIME_AVC
    private var currentBitrate = INIT_BITRATE

    fun start(req: StartWebcamRequest): StartWebcamResponse {
        if (context.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            return StartWebcamResponse.newBuilder()
                .setOk(false)
                .setError("CAMERA permission not granted on Android")
                .build()
        }

        synchronized(lock) {
            stopLocked()

            currentLens = req.lens
            torchEnabled = false
            val reqW = if (req.width > 0) req.width else 1280
            val reqH = if (req.height > 0) req.height else 720
            activeFps = if (req.fps in 10..60) req.fps else 30

            val cameraManager = context.getSystemService(CameraManager::class.java)
                ?: return StartWebcamResponse.newBuilder()
                    .setOk(false)
                    .setError("CameraManager unavailable")
                    .build()

            val cameraId = findCameraId(cameraManager, currentLens)
                ?: return StartWebcamResponse.newBuilder()
                    .setOk(false)
                    .setError("No matching camera found for $currentLens")
                    .build()

            val chosen = chooseSize(cameraManager, cameraId, reqW, reqH)
            activeWidth = chosen.width
            activeHeight = chosen.height

            val thread = HandlerThread("ContinuityWebcam").apply { start() }
            cameraThread = thread
            val handler = Handler(thread.looper)
            cameraHandler = handler

            activeMime = resolveCodecMime(req.videoCodec)
            isStreaming = true
            try {
                startEncoder(activeMime, activeWidth, activeHeight, activeFps)
                val openOk = openCameraAndSession(cameraManager, cameraId, handler)
                if (!openOk) {
                    stopLocked()
                    return StartWebcamResponse.newBuilder()
                        .setOk(false)
                        .setError("Failed to open Camera2 device")
                        .build()
                }
            } catch (e: Exception) {
                Log.e(TAG, "Failed to start webcam", e)
                stopLocked()
                return StartWebcamResponse.newBuilder()
                    .setOk(false)
                    .setError(e.message ?: "Webcam start failed")
                    .build()
            }

            activeMic = req.enableMic &&
                context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
            if (activeMic) {
                startMicCapture()
            }

            Log.i(TAG, "Webcam started: ${activeWidth}x${activeHeight}@${activeFps}fps lens=$currentLens mic=$activeMic")
            return StartWebcamResponse.newBuilder()
                .setOk(true)
                .setWidth(activeWidth)
                .setHeight(activeHeight)
                .setFps(activeFps)
                .setMicEnabled(activeMic)
                .setVideoCodec(activeMime)
                .build()
        }
    }

    fun stop(): Boolean {
        synchronized(lock) {
            stopLocked()
        }
        return true
    }

    fun switchLens(lens: CameraLens): WebcamActionResponse {
        if (!isStreaming) {
            return WebcamActionResponse.newBuilder()
                .setOk(false)
                .setError("Webcam is not active")
                .build()
        }
        val res = start(
            StartWebcamRequest.newBuilder()
                .setLens(lens)
                .setWidth(activeWidth)
                .setHeight(activeHeight)
                .setFps(activeFps)
                .setEnableMic(activeMic)
                .build()
        )
        return WebcamActionResponse.newBuilder()
            .setOk(res.ok)
            .setError(res.error)
            .build()
    }

    fun setTorch(enabled: Boolean): WebcamActionResponse {
        synchronized(lock) {
            val session = captureSession
            val device = cameraDevice
            val surface = inputSurface
            if (!isStreaming || session == null || device == null || surface == null) {
                return WebcamActionResponse.newBuilder()
                    .setOk(false)
                    .setError("Webcam is not active")
                    .build()
            }
            if (currentLens == CameraLens.CAMERA_LENS_FRONT && enabled) {
                return WebcamActionResponse.newBuilder()
                    .setOk(false)
                    .setError("Front camera has no torch")
                    .build()
            }
            return try {
                torchEnabled = enabled
                val req = buildRepeatingRequest(device, surface)
                session.setRepeatingRequest(req, null, cameraHandler)
                WebcamActionResponse.newBuilder().setOk(true).build()
            } catch (e: Exception) {
                WebcamActionResponse.newBuilder()
                    .setOk(false)
                    .setError(e.message ?: "Torch update failed")
                    .build()
            }
        }
    }

    private fun stopLocked() {
        isStreaming = false
        torchEnabled = false

        try {
            captureSession?.stopRepeating()
        } catch (_: Exception) {}
        try {
            captureSession?.close()
        } catch (_: Exception) {}
        captureSession = null

        try {
            cameraDevice?.close()
        } catch (_: Exception) {}
        cameraDevice = null

        try {
            mediaCodec?.signalEndOfInputStream()
        } catch (_: Exception) {}
        encoderThread?.join(500)
        encoderThread = null

        try {
            mediaCodec?.stop()
        } catch (_: Exception) {}
        try {
            mediaCodec?.release()
        } catch (_: Exception) {}
        mediaCodec = null

        try {
            inputSurface?.release()
        } catch (_: Exception) {}
        inputSurface = null

        try {
            audioRecord?.stop()
        } catch (_: Exception) {}
        micThread?.join(500)
        micThread = null
        try {
            audioRecord?.release()
        } catch (_: Exception) {}
        audioRecord = null

        cameraThread?.quitSafely()
        cameraThread = null
        cameraHandler = null
    }

    private fun findCameraId(manager: CameraManager, lens: CameraLens): String? {
        val targetFacing = if (lens == CameraLens.CAMERA_LENS_FRONT) {
            CameraCharacteristics.LENS_FACING_FRONT
        } else {
            CameraCharacteristics.LENS_FACING_BACK
        }
        return manager.cameraIdList.firstOrNull { id ->
            manager.getCameraCharacteristics(id)
                .get(CameraCharacteristics.LENS_FACING) == targetFacing
        } ?: manager.cameraIdList.firstOrNull()
    }

    private fun chooseSize(manager: CameraManager, cameraId: String, targetW: Int, targetH: Int): Size {
        val map = manager.getCameraCharacteristics(cameraId)
            .get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
        val sizes = map?.getOutputSizes(MediaCodec::class.java) ?: return Size(targetW, targetH)
        return sizes.minByOrNull { s ->
            abs(s.width - targetW) + abs(s.height - targetH)
        } ?: Size(targetW, targetH)
    }

    private fun resolveCodecMime(requested: String): String {
        val wantHevc = requested.equals("hevc", ignoreCase = true) ||
            requested.equals("h265", ignoreCase = true) ||
            requested.equals(MIME_HEVC, ignoreCase = true)
        if (wantHevc) {
            val hasHevc = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.any { info ->
                info.isEncoder && info.supportedTypes.any { it.equals(MIME_HEVC, ignoreCase = true) }
            }
            if (hasHevc) return MIME_HEVC
        }
        return MIME_AVC
    }

    private fun startEncoder(mimeType: String, width: Int, height: Int, fps: Int) {
        currentBitrate = INIT_BITRATE
        val format = MediaFormat.createVideoFormat(mimeType, width, height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, currentBitrate)
            setInteger(MediaFormat.KEY_FRAME_RATE, fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
            setInteger(MediaFormat.KEY_BITRATE_MODE, MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR)
        }
        val codec = MediaCodec.createEncoderByType(mimeType)
        codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        val surface = codec.createInputSurface()
        codec.start()
        mediaCodec = codec
        inputSurface = surface

        encoderThread = Thread({
            val info = MediaCodec.BufferInfo()
            var codecConfig: ByteArray? = null
            var lastAbrChangeMs = System.currentTimeMillis()
            var lastDropMs = System.currentTimeMillis()
            while (isStreaming || mediaCodec != null) {
                val outIdx = try {
                    codec.dequeueOutputBuffer(info, 10_000L)
                } catch (_: Exception) {
                    break
                }
                if (outIdx >= 0) {
                    val buf = codec.getOutputBuffer(outIdx)
                    if (buf != null && info.size > 0) {
                        buf.position(info.offset)
                        buf.limit(info.offset + info.size)
                        val bytes = ByteArray(info.size)
                        buf.get(bytes)

                        val sentOk = if ((info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                            codecConfig = bytes
                            QuicTransport.sendCameraData(bytes)
                        } else {
                            if ((info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0) {
                                codecConfig?.let { QuicTransport.sendCameraData(it) }
                            }
                            QuicTransport.sendCameraData(bytes)
                        }

                        val now = System.currentTimeMillis()
                        if (!sentOk) {
                            lastDropMs = now
                            if (now - lastAbrChangeMs >= 300L && currentBitrate > MIN_BITRATE) {
                                val next = (currentBitrate * 3 / 4).coerceAtLeast(MIN_BITRATE)
                                applyBitrate(codec, next, requestSync = true)
                                lastAbrChangeMs = now
                            }
                        } else if (now - lastDropMs >= 3000L && now - lastAbrChangeMs >= 1500L && currentBitrate < MAX_BITRATE) {
                            val next = (currentBitrate * 115 / 100).coerceAtMost(MAX_BITRATE)
                            applyBitrate(codec, next, requestSync = false)
                            lastAbrChangeMs = now
                        }
                    }
                    codec.releaseOutputBuffer(outIdx, false)
                    if ((info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) break
                } else if (outIdx == MediaCodec.INFO_TRY_AGAIN_LATER && !isStreaming) {
                    break
                }
            }
        }, "ContinuityWebcamEncoder").apply { start() }
    }

    private fun applyBitrate(codec: MediaCodec, targetBps: Int, requestSync: Boolean) {
        try {
            val bundle = Bundle().apply {
                putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, targetBps)
                if (requestSync) {
                    putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
                }
            }
            codec.setParameters(bundle)
            currentBitrate = targetBps
        } catch (_: Exception) {}
    }

    @SuppressLint("MissingPermission")
    private fun openCameraAndSession(
        manager: CameraManager,
        cameraId: String,
        handler: Handler
    ): Boolean {
        val openLatch = CountDownLatch(1)
        var opened: CameraDevice? = null

        manager.openCamera(cameraId, object : CameraDevice.StateCallback() {
            override fun onOpened(camera: CameraDevice) {
                opened = camera
                openLatch.countDown()
            }

            override fun onDisconnected(camera: CameraDevice) {
                camera.close()
                openLatch.countDown()
            }

            override fun onError(camera: CameraDevice, error: Int) {
                Log.e(TAG, "CameraDevice error: $error")
                camera.close()
                openLatch.countDown()
            }
        }, handler)

        if (!openLatch.await(5, TimeUnit.SECONDS)) return false
        val device = opened ?: return false
        cameraDevice = device

        val surface = inputSurface ?: return false
        val sessionLatch = CountDownLatch(1)
        var createdSession: CameraCaptureSession? = null

        @Suppress("DEPRECATION")
        device.createCaptureSession(listOf(surface), object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(session: CameraCaptureSession) {
                createdSession = session
                sessionLatch.countDown()
            }

            override fun onConfigureFailed(session: CameraCaptureSession) {
                Log.e(TAG, "CameraCaptureSession configure failed")
                sessionLatch.countDown()
            }
        }, handler)

        if (!sessionLatch.await(5, TimeUnit.SECONDS)) return false
        val session = createdSession ?: return false
        captureSession = session

        val req = buildRepeatingRequest(device, surface)
        session.setRepeatingRequest(req, null, handler)
        return true
    }

    private fun buildRepeatingRequest(device: CameraDevice, surface: Surface): CaptureRequest {
        return device.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
            addTarget(surface)
            set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO)
            set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(activeFps, activeFps))
            set(
                CaptureRequest.FLASH_MODE,
                if (torchEnabled && currentLens == CameraLens.CAMERA_LENS_BACK) {
                    CaptureRequest.FLASH_MODE_TORCH
                } else {
                    CaptureRequest.FLASH_MODE_OFF
                }
            )
        }.build()
    }

    @SuppressLint("MissingPermission")
    private fun startMicCapture() {
        val sampleRate = 48000
        val minBuf = AudioRecord.getMinBufferSize(
            sampleRate,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT
        ).coerceAtLeast(3840)

        val rec = AudioRecord(
            MediaRecorder.AudioSource.VOICE_COMMUNICATION,
            sampleRate,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
            minBuf * 2
        )
        if (rec.state != AudioRecord.STATE_INITIALIZED) {
            Log.w(TAG, "AudioRecord failed to initialize")
            rec.release()
            return
        }
        audioRecord = rec
        rec.startRecording()

        micThread = Thread({
            val buf = ByteArray(1920) // 20ms @ 48kHz mono s16le
            while (isStreaming && audioRecord != null) {
                val read = rec.read(buf, 0, buf.size)
                if (read > 0) {
                    QuicTransport.sendMicData(if (read == buf.size) buf.copyOf() else buf.copyOf(read))
                } else if (read < 0) {
                    break
                }
            }
        }, "ContinuityWebcamMic").apply { start() }
    }
}
