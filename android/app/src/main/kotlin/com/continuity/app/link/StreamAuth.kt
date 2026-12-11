package com.continuity.app.link

import android.util.Log
import java.io.DataInputStream
import java.net.Socket
import java.security.MessageDigest
import java.security.SecureRandom
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLServerSocketFactory

/**
 * Shared helpers for stable DeviceLink port binding and per-session stream token authentication.
 */
object StreamAuth {
    private const val TAG = "StreamAuth"
    const val PREFERRED_LINK_PORT = 42817
    private const val TOKEN_BYTES = 16
    const val TOKEN_ASCII_LEN = TOKEN_BYTES * 2
    private val rng = SecureRandom()

    fun generateToken(): String {
        val bytes = ByteArray(TOKEN_BYTES)
        rng.nextBytes(bytes)
        return bytes.joinToString("") { "%02x".format(it) }
    }

    fun verifyClientToken(sock: Socket, expectedToken: String): Boolean {
        if (expectedToken.length != TOKEN_ASCII_LEN) return false
        return try {
            sock.soTimeout = 2000
            val buf = ByteArray(TOKEN_ASCII_LEN)
            DataInputStream(sock.getInputStream()).readFully(buf)
            sock.soTimeout = 0
            MessageDigest.isEqual(buf, expectedToken.toByteArray(Charsets.US_ASCII))
        } catch (e: Exception) {
            Log.w(TAG, "Stream auth failed from ${sock.remoteSocketAddress}: ${e.message}")
            false
        }
    }

    fun createPreferredServerSocket(
        factory: SSLServerSocketFactory,
        preferredPort: Int = PREFERRED_LINK_PORT
    ): SSLServerSocket {
        return try {
            (factory.createServerSocket(preferredPort) as SSLServerSocket).apply {
                reuseAddress = true
                wantClientAuth = true
                enabledProtocols = arrayOf("TLSv1.3", "TLSv1.2")
            }
        } catch (e: Exception) {
            Log.w(TAG, "Preferred port $preferredPort unavailable (${e.message}), falling back to ephemeral")
            (factory.createServerSocket(0) as SSLServerSocket).apply {
                wantClientAuth = true
                enabledProtocols = arrayOf("TLSv1.3", "TLSv1.2")
            }
        }
    }
}
