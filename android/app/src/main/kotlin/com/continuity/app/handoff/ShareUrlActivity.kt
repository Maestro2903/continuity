package com.continuity.app.handoff

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.widget.Toast

/**
 * Lightweight Share Sheet target ("Open on PC") that forwards shared HTTP/HTTPS URLs to continuityd.
 */
class ShareUrlActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (intent?.action == Intent.ACTION_SEND && intent.type?.startsWith("text/") == true) {
            val shared = intent.getStringExtra(Intent.EXTRA_TEXT)
                ?: intent.getStringExtra(Intent.EXTRA_SUBJECT)
            val url = UrlHandoffHandler.extractFirstUrl(shared)
            if (url != null && UrlHandoffHandler.sendUrlToPc(url)) {
                Toast.makeText(this, "Sent URL to PC", Toast.LENGTH_SHORT).show()
            } else {
                Toast.makeText(this, "No valid http/https URL found", Toast.LENGTH_SHORT).show()
            }
        }
        finish()
    }
}
