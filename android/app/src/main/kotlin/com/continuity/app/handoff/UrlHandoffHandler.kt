package com.continuity.app.handoff

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.util.Log
import com.continuity.app.link.QuicTransport
import com.continuity.proto.Envelope
import com.continuity.proto.OpenUrlRequest
import java.util.concurrent.atomic.AtomicLong

/**
 * Handles bidirectional URL handoff between Linux (xdg-open) and Android (ACTION_VIEW / Share Sheet).
 */
object UrlHandoffHandler {
    private const val TAG = "UrlHandoffHandler"
    private val reqCounter = AtomicLong(20_000_000L)
    private val urlRegex = Regex("""https?://[^\s<>"']+""", RegexOption.IGNORE_CASE)

    fun isValidHttpUrl(url: String): Boolean {
        val u = runCatching { Uri.parse(url.trim()) }.getOrNull() ?: return false
        val scheme = u.scheme?.lowercase() ?: return false
        return (scheme == "http" || scheme == "https") && !u.host.isNullOrBlank()
    }

    fun extractFirstUrl(text: String?): String? {
        if (text.isNullOrBlank()) return null
        val match = urlRegex.find(text.trim()) ?: return null
        val candidate = match.value.trimEnd('.', ',', ';', ')', ']')
        return candidate.takeIf { isValidHttpUrl(it) }
    }

    fun openUrlOnAndroid(context: Context, rawUrl: String): Boolean {
        val url = rawUrl.trim()
        if (!isValidHttpUrl(url)) {
            Log.w(TAG, "Rejected invalid URL: $rawUrl")
            return false
        }
        return try {
            val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(intent)
            Log.i(TAG, "Opened URL on Android: $url")
            true
        } catch (e: Throwable) {
            Log.e(TAG, "Failed to open URL: $url", e)
            false
        }
    }

    fun sendUrlToPc(url: String): Boolean {
        if (!isValidHttpUrl(url)) return false
        val env = Envelope.newBuilder()
            .setRequestId(reqCounter.incrementAndGet())
            .setOpenUrlRequest(OpenUrlRequest.newBuilder().setUrl(url.trim()).build())
            .build()
        QuicTransport.sendEvent(env.toByteArray())
        Log.i(TAG, "Sent URL to PC: $url")
        return true
    }
}
