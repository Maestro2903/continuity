package com.continuity.app.link

import android.content.Context
import android.util.Base64
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.math.BigInteger
import java.nio.charset.StandardCharsets
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.Signature
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.security.spec.ECGenParameterSpec
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.TrustManager
import javax.net.ssl.X509TrustManager

class CertStore(private val context: Context) {
    private val prefs = context.getSharedPreferences("continuity_link", Context.MODE_PRIVATE)
    private val p12File = File(context.filesDir, "device_identity.p12")

    companion object {
        private const val ALIAS = "continuity_server"
        private val P12_PASS = "continuity".toCharArray()
        private const val PREF_DEVICE_ID = "device_id"
        private const val PREF_PINNED_CERTS = "pinned_client_certs"

        fun sha256Hex(bytes: ByteArray): String {
            val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
            return digest.joinToString("") { "%02x".format(it) }
        }
    }

    fun getOrCreateDeviceId(): String {
        val existing = prefs.getString(PREF_DEVICE_ID, null)
        if (!existing.isNullOrEmpty()) return existing
        val created = java.util.UUID.randomUUID().toString()
        prefs.edit().putString(PREF_DEVICE_ID, created).apply()
        return created
    }

    private fun loadOrCreateKeyStore(): KeyStore {
        val ks = KeyStore.getInstance("PKCS12")
        if (p12File.exists()) {
            p12File.inputStream().use { ks.load(it, P12_PASS) }
            if (ks.containsAlias(ALIAS)) return ks
        }
        ks.load(null, P12_PASS)

        val kpg = KeyPairGenerator.getInstance("EC")
        kpg.initialize(ECGenParameterSpec("secp256r1"), SecureRandom())
        val kp = kpg.generateKeyPair()

        val certDer = buildSelfSignedCertDer(kp.public.encoded, kp.private)
        val cert = CertificateFactory.getInstance("X.509")
            .generateCertificate(ByteArrayInputStream(certDer)) as X509Certificate

        ks.setKeyEntry(ALIAS, kp.private, P12_PASS, arrayOf(cert))
        p12File.outputStream().use { ks.store(it, P12_PASS) }
        return ks
    }

    fun ensureIdentityCert(): X509Certificate {
        val ks = loadOrCreateKeyStore()
        return ks.getCertificate(ALIAS) as X509Certificate
    }

    fun exportIdentityDer(): Pair<ByteArray, ByteArray> {
        val ks = loadOrCreateKeyStore()
        val cert = ks.getCertificate(ALIAS) as X509Certificate
        val key = ks.getKey(ALIAS, P12_PASS) as java.security.PrivateKey
        return cert.encoded to key.encoded
    }

    fun serverFingerprintHex(): String = sha256Hex(ensureIdentityCert().encoded)

    fun buildServerSslContext(): SSLContext {
        val ks = loadOrCreateKeyStore()
        val kmf = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm())
        kmf.init(ks, P12_PASS)

        // We enforce client cert pinning at the session/application boundary so
        // unpinned clients can still connect for initial PIN-authenticated PairRequest.
        val trustAll = arrayOf<TrustManager>(object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {}
            override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {}
            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
        })

        return SSLContext.getInstance("TLSv1.3").apply {
            init(kmf.keyManagers, trustAll, SecureRandom())
        }
    }

    private fun pinnedCerts(): Set<String> =
        prefs.getStringSet(PREF_PINNED_CERTS, emptySet()).orEmpty()

    fun isClientCertPinned(certDer: ByteArray): Boolean =
        certDer.isNotEmpty() && pinnedCerts().contains(Base64.encodeToString(certDer, Base64.NO_WRAP))

    fun pinClientCert(certDer: ByteArray) {
        val current = HashSet(pinnedCerts())
        current.add(Base64.encodeToString(certDer, Base64.NO_WRAP))
        prefs.edit().putStringSet(PREF_PINNED_CERTS, current).apply()
    }

    fun pinnedClientCount(): Int = pinnedCerts().size

    fun clearPinnedClients() {
        prefs.edit().remove(PREF_PINNED_CERTS).remove("pinned_client_fps").apply()
    }

    // Minimal ASN.1 DER encoder for self-signed X.509 v3 ECDSA-SHA256 certificate.
    private fun buildSelfSignedCertDer(
        spkiDer: ByteArray,
        privateKey: java.security.PrivateKey
    ): ByteArray {
        val ecdsaSha256Oid = derOid(byteArrayOf(0x2A, 0x86.toByte(), 0x48, 0xCE.toByte(), 0x3D, 0x04, 0x03, 0x02))
        val sigAlg = derSeq(ecdsaSha256Oid)

        val cnOid = derOid(byteArrayOf(0x55, 0x04, 0x03))
        val cnVal = derTag(0x0C, "ProjectContinuity Android".toByteArray(StandardCharsets.UTF_8))
        val rdn = derTag(0x31, derSeq(cnOid, cnVal))
        val name = derSeq(rdn)

        val serialBytes = ByteArray(8).also { SecureRandom().nextBytes(it) }
        val serial = derInteger(BigInteger(1, serialBytes))
        val version = derTag(0xA0, derInteger(BigInteger.valueOf(2)))
        val validity = derSeq(
            derTag(0x17, "250101000000Z".toByteArray(StandardCharsets.US_ASCII)),
            derTag(0x17, "350101000000Z".toByteArray(StandardCharsets.US_ASCII))
        )

        val tbs = derSeq(version, serial, sigAlg, name, validity, name, spkiDer)
        val signer = Signature.getInstance("SHA256withECDSA").apply {
            initSign(privateKey)
            update(tbs)
        }
        val sigBytes = signer.sign()
        val sigBitString = derTag(0x03, byteArrayOf(0x00) + sigBytes)
        return derSeq(tbs, sigAlg, sigBitString)
    }

    private fun derSeq(vararg items: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        items.forEach { out.write(it) }
        return derTag(0x30, out.toByteArray())
    }

    private fun derOid(encodedOidBody: ByteArray): ByteArray = derTag(0x06, encodedOidBody)

    private fun derInteger(value: BigInteger): ByteArray = derTag(0x02, value.toByteArray())

    private fun derTag(tag: Int, content: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        out.write(tag)
        val len = content.size
        when {
            len < 128 -> out.write(len)
            len < 256 -> {
                out.write(0x81)
                out.write(len)
            }
            else -> {
                out.write(0x82)
                out.write((len shr 8) and 0xFF)
                out.write(len and 0xFF)
            }
        }
        out.write(content)
        return out.toByteArray()
    }
}
