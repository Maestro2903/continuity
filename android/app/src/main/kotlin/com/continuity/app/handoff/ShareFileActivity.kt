package com.continuity.app.handoff

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import java.util.concurrent.Executors

/**
 * Share Sheet target ("Send to PC") that streams shared files over QUIC STREAM_FILE (0x06).
 */
class ShareFileActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uris = extractUris(intent)
        if (uris.isEmpty()) {
            Toast.makeText(this, "No file selected", Toast.LENGTH_SHORT).show()
            finish()
            return
        }

        val prepared = mutableListOf<FileHandoffManager.PreparedFile>()
        var prepError: String? = null
        for (uri in uris) {
            val res = FileHandoffManager.prepareUri(this, uri)
            if (res.isSuccess) {
                prepared.add(res.getOrThrow())
            } else {
                prepError = res.exceptionOrNull()?.message
            }
        }

        if (prepared.isEmpty()) {
            Toast.makeText(this, "Cannot read shared file(s): ${prepError ?: "permission denied"}", Toast.LENGTH_LONG).show()
            finish()
            return
        }

        val appCtx = applicationContext
        val total = uris.size
        Toast.makeText(this, "Sending ${prepared.size} file(s) to PC...", Toast.LENGTH_SHORT).show()
        EXECUTOR.execute {
            var okCount = 0
            var lastErr: String? = prepError
            for (item in prepared) {
                val res = FileHandoffManager.sendPreparedToPc(item)
                if (res.isSuccess) {
                    okCount++
                } else {
                    item.close()
                    lastErr = res.exceptionOrNull()?.message
                }
            }
            val msg = if (okCount == total) {
                "Sent $okCount file(s) to ~/Downloads/Continuity"
            } else {
                "Sent $okCount/$total: ${lastErr ?: "error"}"
            }
            android.os.Handler(appCtx.mainLooper).post {
                Toast.makeText(appCtx, msg, Toast.LENGTH_LONG).show()
            }
        }
        finish()
    }

    @Suppress("DEPRECATION")
    private fun extractUris(intent: Intent?): List<Uri> {
        if (intent == null) return emptyList()
        return when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(intent.getParcelableExtra(Intent.EXTRA_STREAM))
            Intent.ACTION_SEND_MULTIPLE ->
                intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM) ?: emptyList()
            else -> emptyList()
        }
    }

    companion object {
        private val EXECUTOR = Executors.newSingleThreadExecutor()
    }
}
