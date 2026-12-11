package com.continuity.app.link

import java.net.URI
import java.net.URISyntaxException
import java.net.URLDecoder
import java.util.Base64

internal class PairingQr(
    val fingerprint: ByteArray,
    val secret: ByteArray,
    val name: String,
    val sessionId: String
) {
    companion object {
        private val fingerprintPattern = Regex("[0-9a-fA-F]{64}")
        private val sessionIdPattern = Regex("[0-9a-f]{16}")
        // A canonical 32-byte encoding has 43 characters and two zero trailing bits.
        private val secretPattern = Regex("[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]")

        fun parse(text: String): PairingQr? {
            val uri = try {
                URI(text)
            } catch (_: URISyntaxException) {
                return null
            }
            if (uri.scheme != "continuity" || uri.rawAuthority != "pair" ||
                uri.rawPath != "" || uri.rawFragment != null
            ) return null

            val fields = mutableMapOf<String, String>()
            for (field in (uri.rawQuery ?: return null).split('&')) {
                val parts = field.split('=', limit = 2)
                if (parts.size != 2 || fields.put(parts[0], parts[1]) != null) return null
            }
            if (fields.keys != setOf("v", "fp", "s", "n", "id") || fields["v"] != "2") return null
            val sessionId = fields.getValue("id")
            if (!sessionIdPattern.matches(sessionId)) return null
            val fingerprint = fields.getValue("fp")
            val secret = fields.getValue("s")
            if (!fingerprintPattern.matches(fingerprint) || !secretPattern.matches(secret)) return null
            val name = URLDecoder.decode(fields.getValue("n").replace("+", "%2B"), Charsets.UTF_8.name())
            if (name.isBlank() || name.any { it.isISOControl() || it == '\uFFFD' }) return null

            return PairingQr(
                ByteArray(32) { fingerprint.substring(it * 2, it * 2 + 2).toInt(16).toByte() },
                Base64.getUrlDecoder().decode(secret),
                name,
                sessionId
            )
        }
    }
}
