package com.continuity.app.handoff

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.core.content.FileProvider
import com.continuity.app.link.QuicTransport
import com.continuity.app.vdm.ShizukuTaskManager
import com.continuity.app.vdm.VdmCompat
import com.continuity.proto.ClipboardUpdate
import com.continuity.proto.Envelope
import com.google.protobuf.ByteString
import java.io.File
import java.security.MessageDigest
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/**
 * Rich bidirectional clipboard sync (images, HTML, plain text) over QUIC.
 * Uses Shizuku (uid 2000) IClipboard for the phone clipboard and VirtualDevice ClipboardManager
 * for casted apps, with SHA-256 + timestamp deduplication.
 */
class ClipboardSyncManager(private val context: Context) {
    companion object {
        private const val TAG = "ClipboardSyncManager"
        private const val MAX_TEXT_CHARS = 1_000_000
        private const val MAX_IMAGE_BYTES = 16 * 1024 * 1024
        private const val MAX_CACHED_IMAGES = 5
    }

    @Volatile
    private var vdClipboardManager: ClipboardManager? = null
    private val mainHandler = Handler(Looper.getMainLooper())
    private val ioExecutor = Executors.newSingleThreadExecutor()
    private val lastDigest = AtomicReference<ByteArray?>(null)
    private val lastTimestampMs = AtomicLong(0L)
    private val reqCounter = AtomicLong(10_000_000L)

    private val vdListener = ClipboardManager.OnPrimaryClipChangedListener {
        readAndSendFromVd()
    }

    fun attachVirtualDevice(virtualDevice: Any) {
        val prev = vdClipboardManager
        if (prev != null) {
            mainHandler.post { runCatching { prev.removePrimaryClipChangedListener(vdListener) } }
        }
        val vdCm = VdmCompat.getVirtualDeviceClipboard(virtualDevice)
        vdClipboardManager = vdCm
        if (vdCm != null) {
            mainHandler.post { runCatching { vdCm.addPrimaryClipChangedListener(vdListener) } }
            val vdId = VdmCompat.getVirtualDeviceId(virtualDevice)
            Log.i(TAG, "Attached VirtualDevice clipboard (vdDeviceId=$vdId)")
        }
    }

    fun start() {
        ShizukuTaskManager.setClipboardObserver {
            ioExecutor.execute {
                val payload = ShizukuTaskManager.getClipboardPayload() ?: return@execute
                sendPayload(payload.mimeType, payload.text, payload.htmlText, payload.data)
            }
        }
        Log.i(TAG, "Rich clipboard sync started")
    }

    fun stop() {
        ShizukuTaskManager.setClipboardObserver(null)
        mainHandler.post {
            runCatching { vdClipboardManager?.removePrimaryClipChangedListener(vdListener) }
        }
        vdClipboardManager = null
        ioExecutor.shutdownNow()
    }

    private fun readAndSendFromVd() {
        val cm = vdClipboardManager ?: return
        val clip = runCatching { cm.primaryClip }.getOrNull() ?: return
        if (clip.itemCount <= 0) return
        val item = clip.getItemAt(0)
        val uri = item.uri
        val uriMime = uri?.let { runCatching { context.contentResolver.getType(it) }.getOrNull() }
        if (uri != null && uriMime != null && uriMime.startsWith("image/")) {
            ioExecutor.execute {
                val bytes = runCatching {
                    context.contentResolver.openInputStream(uri)?.use { it.readBytes() }
                }.getOrNull() ?: return@execute
                if (bytes.isNotEmpty() && bytes.size <= MAX_IMAGE_BYTES) {
                    sendPayload(uriMime, "", "", bytes)
                }
            }
            return
        }
        val html = item.htmlText?.takeIf { it.isNotBlank() } ?: ""
        val text = item.text?.toString()
            ?: uri?.takeIf { it.scheme == "http" || it.scheme == "https" }?.toString()
            ?: ""
        if (text.isEmpty() && html.isEmpty()) return
        val mime = if (html.isNotEmpty()) "text/html" else "text/plain"
        sendPayload(mime, text, html, ByteArray(0))
    }

    private fun computeDigest(mime: String, text: String, html: String, data: ByteArray): ByteArray {
        val md = MessageDigest.getInstance("SHA-256")
        md.update(mime.toByteArray(Charsets.UTF_8))
        md.update(0)
        md.update(text.toByteArray(Charsets.UTF_8))
        md.update(0)
        md.update(html.toByteArray(Charsets.UTF_8))
        md.update(0)
        md.update(data)
        return md.digest()
    }

    private fun sendPayload(rawMime: String, rawText: String, rawHtml: String, data: ByteArray) {
        val mime = rawMime.ifEmpty { "text/plain" }
        val text = if (rawText.length > MAX_TEXT_CHARS) rawText.substring(0, MAX_TEXT_CHARS) else rawText
        val html = if (rawHtml.length > MAX_TEXT_CHARS) rawHtml.substring(0, MAX_TEXT_CHARS) else rawHtml
        if (!mime.startsWith("image/") && text.isEmpty() && html.isEmpty()) return
        if (mime.startsWith("image/") && (data.isEmpty() || data.size > MAX_IMAGE_BYTES)) return

        val digest = computeDigest(mime, text, html, data)
        val prev = lastDigest.get()
        if (prev != null && prev.contentEquals(digest)) return

        val now = System.currentTimeMillis()
        lastDigest.set(digest)
        lastTimestampMs.set(now)

        val cu = ClipboardUpdate.newBuilder()
            .setMimeType(mime)
            .setText(text)
            .setHtmlText(html)
            .setTimestampMs(now)
            .apply {
                if (data.isNotEmpty()) setData(ByteString.copyFrom(data))
            }
            .build()
        val env = Envelope.newBuilder()
            .setRequestId(reqCounter.incrementAndGet())
            .setClipboardUpdate(cu)
            .build()
        QuicTransport.sendEvent(env.toByteArray())
        Log.i(TAG, "Sent local clipboard ($mime, text=${text.length}, bytes=${data.size})")
    }

    private fun saveImageToPrivateCache(mime: String, data: ByteArray): Uri? {
        val ext = when (mime.lowercase()) {
            "image/jpeg", "image/jpg" -> "jpg"
            "image/webp" -> "webp"
            else -> "png"
        }
        val dir = File(context.cacheDir, "clip_images")
        if (!dir.exists() && !dir.mkdirs()) return null

        // Auto-prune older cached clipboard images (keep newest MAX_CACHED_IMAGES - 1 before writing).
        dir.listFiles()
            ?.sortedByDescending { it.lastModified() }
            ?.drop(MAX_CACHED_IMAGES - 1)
            ?.forEach { runCatching { it.delete() } }

        val outFile = File(dir, "clip_${System.currentTimeMillis()}.$ext")
        return try {
            outFile.writeBytes(data)
            val uri = FileProvider.getUriForFile(
                context,
                "${context.packageName}.fileprovider",
                outFile
            )
            runCatching {
                context.grantUriPermission(
                    "com.android.shell",
                    uri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION
                )
            }
            uri
        } catch (e: Throwable) {
            Log.w(TAG, "Private cache image save failed: ${e.message}")
            runCatching { outFile.delete() }
            null
        }
    }

    fun applyRemoteClipboard(update: ClipboardUpdate) {
        val mime = update.mimeType.ifEmpty { "text/plain" }
        val text = if (update.text.length > MAX_TEXT_CHARS) update.text.substring(0, MAX_TEXT_CHARS) else update.text
        val html = if (update.htmlText.length > MAX_TEXT_CHARS) update.htmlText.substring(0, MAX_TEXT_CHARS) else update.htmlText
        val data = update.data.toByteArray()
        val isImage = mime.startsWith("image/") && data.isNotEmpty() && data.size <= MAX_IMAGE_BYTES
        if (!isImage && text.isEmpty() && html.isEmpty()) return

        val ts = update.timestampMs
        if (ts > 0 && ts <= lastTimestampMs.get()) return
        val digest = computeDigest(mime, text, html, data)
        val prev = lastDigest.get()
        if (prev != null && prev.contentEquals(digest)) return

        lastDigest.set(digest)
        lastTimestampMs.set(if (ts > 0) ts else System.currentTimeMillis())

        val imageUri = if (isImage) saveImageToPrivateCache(mime, data) else null
        if (isImage && imageUri == null) return

        val shizukuOk = ShizukuTaskManager.setClipboardClip(
            mimeType = mime,
            text = text,
            htmlText = html,
            uriString = imageUri?.toString()
        )
        val vdCm = vdClipboardManager
        if (vdCm != null) {
            mainHandler.post {
                val clip = when {
                    isImage && imageUri != null -> ClipData.newUri(context.contentResolver, "Continuity", imageUri)
                    mime == "text/html" && html.isNotEmpty() -> ClipData.newHtmlText("Continuity", text, html)
                    else -> ClipData.newPlainText("Continuity", text)
                }
                runCatching { vdCm.setPrimaryClip(clip) }
            }
        }
        Log.i(TAG, "Applied remote clipboard ($mime, text=${text.length}, bytes=${data.size}, shizuku=$shizukuOk, vd=${vdCm != null})")
    }
}
