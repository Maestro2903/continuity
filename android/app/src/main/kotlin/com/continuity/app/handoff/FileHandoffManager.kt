package com.continuity.app.handoff

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Log
import com.continuity.app.link.QuicTransport
import com.continuity.proto.FileTransferAck
import com.continuity.proto.FileTransferHeader
import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentHashMap

/**
 * Handles bidirectional file transfers over QUIC STREAM_FILE (0x06):
 * - Incoming files from Linux are streamed into MediaStore Downloads/Continuity.
 * - Outgoing files from Android Share Sheet are streamed from ContentResolver FD to Linux.
 */
object FileHandoffManager {
    private const val TAG = "FileHandoffManager"
    private const val FILE_CHANNEL_ID = "continuity_files"

    private data class PendingRx(val uri: Uri, val fileName: String, val mimeType: String)

    data class PreparedFile(
        val fileName: String,
        val mimeType: String,
        val sizeBytes: Long,
        val pfd: android.os.ParcelFileDescriptor
    ) : AutoCloseable {
        override fun close() {
            runCatching { pfd.close() }
        }
    }

    private val pendingRx = ConcurrentHashMap<Long, PendingRx>()

    private fun sanitizeName(raw: String): String {
        val base = raw.substringAfterLast('/').substringAfterLast('\\').trim()
        val cleaned = base.filter { !it.isISOControl() && it != '/' && it != '\\' }
        return if (cleaned.isBlank() || cleaned == "." || cleaned == "..") "continuity_file" else cleaned
    }

    fun incomingFileSpec(headerBytes: ByteArray): ByteArray? {
        val hdr = runCatching { FileTransferHeader.parseFrom(headerBytes) }.getOrNull() ?: return null
        val hash = hdr.sha256.toByteArray()
        if (hash.isNotEmpty() && hash.size != 32) return null
        return ByteBuffer.allocate(Long.SIZE_BYTES + hash.size).putLong(hdr.sizeBytes).put(hash).array()
    }

    fun onFileIncoming(context: Context, receiveId: Long, headerBytes: ByteArray): Int {
        return try {
            val hdr = FileTransferHeader.parseFrom(headerBytes)
            val safeName = sanitizeName(hdr.fileName)
            val mime = hdr.mimeType.ifBlank { "application/octet-stream" }
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, safeName)
                put(MediaStore.Downloads.MIME_TYPE, mime)
                put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/Continuity")
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val resolver = context.contentResolver
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: return -1
            val pfd = resolver.openFileDescriptor(uri, "w") ?: run {
                resolver.delete(uri, null, null)
                return -1
            }
            pendingRx[receiveId] = PendingRx(uri, safeName, mime)
            Log.i(TAG, "Receiving file $safeName (${hdr.sizeBytes} bytes) -> $uri")
            pfd.detachFd()
        } catch (e: Exception) {
            Log.e(TAG, "onFileIncoming failed", e)
            -1
        }
    }

    fun onFileComplete(context: Context, receiveId: Long, headerBytes: ByteArray, ok: Boolean, error: String): ByteArray {
        val hdr = runCatching { FileTransferHeader.parseFrom(headerBytes) }.getOrNull()
        val transferId = hdr?.transferId ?: ""
        val pending = pendingRx.remove(receiveId)
        val resolver = context.contentResolver

        val ack = if (ok && pending != null) {
            runCatching {
                val values = ContentValues().apply {
                    put(MediaStore.Downloads.IS_PENDING, 0)
                }
                resolver.update(pending.uri, values, null, null)
                showReceivedNotification(context, pending)
            }.fold(
                onSuccess = {
                    val saved = "Downloads/Continuity/${pending.fileName}"
                    Log.i(TAG, "Saved incoming file -> $saved")
                    FileTransferAck.newBuilder()
                        .setTransferId(transferId)
                        .setOk(true)
                        .setSavedPath(saved)
                        .build()
                },
                onFailure = { e ->
                    runCatching { resolver.delete(pending.uri, null, null) }
                    FileTransferAck.newBuilder()
                        .setTransferId(transferId)
                        .setOk(false)
                        .setError(e.message ?: "finalize failed")
                        .build()
                }
            )
        } else {
            if (pending != null) {
                runCatching { resolver.delete(pending.uri, null, null) }
            }
            FileTransferAck.newBuilder()
                .setTransferId(transferId)
                .setOk(false)
                .setError(error.ifBlank { "File transfer failed" })
                .build()
        }
        return ack.toByteArray()
    }

    fun prepareUri(context: Context, uri: Uri): Result<PreparedFile> = runCatching {
        val resolver = context.contentResolver
        var displayName: String? = null
        var sizeBytes = 0L
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val nameIdx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                val sizeIdx = c.getColumnIndex(OpenableColumns.SIZE)
                if (nameIdx >= 0) displayName = c.getString(nameIdx)
                if (sizeIdx >= 0 && !c.isNull(sizeIdx)) sizeBytes = c.getLong(sizeIdx)
            }
        }
        val pfd = resolver.openFileDescriptor(uri, "r")
            ?: error("Cannot open shared file")
        if (sizeBytes <= 0L && pfd.statSize > 0L) {
            sizeBytes = pfd.statSize
        }
        val safeName = sanitizeName(displayName ?: uri.lastPathSegment ?: "shared_file")
        val mime = resolver.getType(uri) ?: "application/octet-stream"
        PreparedFile(safeName, mime, sizeBytes.coerceAtLeast(0L), pfd)
    }

    fun sendPreparedToPc(prepared: PreparedFile): Result<FileTransferAck> = runCatching {
        val transferId = "android-${System.currentTimeMillis()}"
        val hdr = FileTransferHeader.newBuilder()
            .setTransferId(transferId)
            .setFileName(prepared.fileName)
            .setMimeType(prepared.mimeType)
            .setSizeBytes(prepared.sizeBytes)
            .build()

        val ackBytes = QuicTransport.sendFile(hdr.toByteArray(), prepared.pfd.detachFd())
            ?: error("No active PC connection or transfer failed")
        val ack = FileTransferAck.parseFrom(ackBytes)
        if (!ack.ok) {
            error(ack.error.ifBlank { "PC rejected file transfer" })
        }
        Log.i(TAG, "Sent ${prepared.fileName} (${prepared.sizeBytes} bytes) -> ${ack.savedPath}")
        ack
    }

    fun sendUriToPc(context: Context, uri: Uri): Result<FileTransferAck> =
        prepareUri(context, uri).mapCatching { prepared ->
            try {
                sendPreparedToPc(prepared).getOrThrow()
            } catch (e: Throwable) {
                prepared.close()
                throw e
            }
        }

    private fun showReceivedNotification(context: Context, pending: PendingRx) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        if (nm.getNotificationChannel(FILE_CHANNEL_ID) == null) {
            nm.createNotificationChannel(
                NotificationChannel(FILE_CHANNEL_ID, "File Transfers", NotificationManager.IMPORTANCE_DEFAULT)
            )
        }
        val viewIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(pending.uri, pending.mimeType)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        val pi = PendingIntent.getActivity(
            context,
            pending.uri.hashCode(),
            viewIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val notif = android.app.Notification.Builder(context, FILE_CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentTitle("Received from PC")
            .setContentText("${pending.fileName} saved to Downloads/Continuity")
            .setContentIntent(pi)
            .setAutoCancel(true)
            .build()
        nm.notify(pending.uri.hashCode(), notif)
    }
}
