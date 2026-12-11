package com.continuity.app.link

import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentHashMap

/**
 * Kotlin bridge to libcontinuity_quic.so (Quinn QUIC server with mTLS + DirectByteBuffer media).
 */
object QuicTransport {
    init {
        System.loadLibrary("continuity_quic")
    }

    interface Callback {
        fun isPeerPinned(certDer: ByteArray): Boolean
        fun onControlMessage(connId: Long, certDer: ByteArray, pairingOnly: Boolean, reqBytes: ByteArray): ByteArray?
        fun onInputMessage(envBytes: ByteArray)
        fun onAbrFeedback(displayId: Int, data: ByteArray)
        fun onFileSpec(headerBytes: ByteArray): ByteArray? = null
        fun onFileIncoming(receiveId: Long, headerBytes: ByteArray): Int = -1
        fun onFileComplete(receiveId: Long, headerBytes: ByteArray, ok: Boolean, error: String): ByteArray? = null
        fun onFsMessage(reqBytes: ByteArray): ByteArray? = null
    }

    private val abrHandlers = ConcurrentHashMap<Int, (ByteArray) -> Unit>()
    @Volatile private var activeCallback: Callback? = null

    fun registerAbrHandler(displayId: Int, handler: (ByteArray) -> Unit) {
        abrHandlers[displayId] = handler
    }

    fun unregisterAbrHandler(displayId: Int) {
        abrHandlers.remove(displayId)
    }

    fun startServer(certDer: ByteArray, keyPkcs8Der: ByteArray, preferredPort: Int, cb: Callback): Int {
        activeCallback = cb
        val bridge = object {
            @Suppress("unused")
            fun isPeerPinned(certDer: ByteArray): Boolean = activeCallback?.isPeerPinned(certDer) == true

            @Suppress("unused")
            fun onControlMessage(connId: Long, certDer: ByteArray, pairingOnly: Boolean, reqBytes: ByteArray): ByteArray? =
                activeCallback?.onControlMessage(connId, certDer, pairingOnly, reqBytes)

            @Suppress("unused")
            fun onInputMessage(envBytes: ByteArray) {
                activeCallback?.onInputMessage(envBytes)
            }

            @Suppress("unused")
            fun onAbrFeedback(displayId: Int, data: ByteArray) {
                abrHandlers[displayId]?.invoke(data)
                activeCallback?.onAbrFeedback(displayId, data)
            }

            @Suppress("unused")
            fun onFileSpec(headerBytes: ByteArray): ByteArray? =
                activeCallback?.onFileSpec(headerBytes)

            @Suppress("unused")
            fun onFileIncoming(receiveId: Long, headerBytes: ByteArray): Int =
                activeCallback?.onFileIncoming(receiveId, headerBytes) ?: -1

            @Suppress("unused")
            fun onFileComplete(receiveId: Long, headerBytes: ByteArray, ok: Boolean, error: String): ByteArray? =
                activeCallback?.onFileComplete(receiveId, headerBytes, ok, error)

            @Suppress("unused")
            fun onFsMessage(reqBytes: ByteArray): ByteArray? =
                activeCallback?.onFsMessage(reqBytes)
        }
        return nativeStartServer(certDer, keyPkcs8Der, preferredPort, bridge)
    }

    fun disconnectPeers() = nativeDisconnectPeers()

    fun stopServer() {
        activeCallback = null
        nativeStopServer()
    }

    fun sendVideoDirect(displayId: Int, buf: ByteBuffer, offset: Int, len: Int, isHeader: Boolean) {
        nativeSendVideoDirect(displayId, buf, offset, len, if (isHeader) 1 else 0)
    }

    fun sendVideoBytes(displayId: Int, bytes: ByteArray, isHeader: Boolean) {
        nativeSendVideoBytes(displayId, bytes, if (isHeader) 1 else 0)
    }

    fun sendAudioDirect(displayId: Int, buf: ByteBuffer, offset: Int, len: Int) {
        nativeSendAudioDirect(displayId, buf, offset, len)
    }

    fun setAudioHeader(displayId: Int, header: ByteArray) {
        nativeSetAudioHeader(displayId, header)
    }

    fun clearMediaSession(displayId: Int) {
        abrHandlers.remove(displayId)
        nativeClearMediaSession(displayId)
    }

    fun sendEvent(envBytes: ByteArray) {
        nativeSendEvent(envBytes)
    }

    fun sendFile(headerBytes: ByteArray, fd: Int): ByteArray? = nativeSendFile(headerBytes, fd)

    fun sendCameraData(data: ByteArray): Boolean = nativeSendCameraData(data)

    fun sendMicData(data: ByteArray) {
        nativeSendMicData(data)
    }

    private external fun nativeStartServer(
        certDer: ByteArray,
        keyPkcs8Der: ByteArray,
        preferredPort: Int,
        callback: Any
    ): Int

    private external fun nativeDisconnectPeers()
    private external fun nativeStopServer()
    private external fun nativeSendVideoDirect(displayId: Int, buf: ByteBuffer, offset: Int, len: Int, isHeader: Int)
    private external fun nativeSendVideoBytes(displayId: Int, bytes: ByteArray, isHeader: Int)
    private external fun nativeSendAudioDirect(displayId: Int, buf: ByteBuffer, offset: Int, len: Int)
    private external fun nativeSetAudioHeader(displayId: Int, header: ByteArray)
    private external fun nativeClearMediaSession(displayId: Int)
    private external fun nativeSendEvent(envBytes: ByteArray)
    private external fun nativeSendFile(headerBytes: ByteArray, fd: Int): ByteArray?
    private external fun nativeSendCameraData(data: ByteArray): Boolean
    private external fun nativeSendMicData(data: ByteArray)
}
