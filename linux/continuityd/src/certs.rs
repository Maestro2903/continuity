use anyhow::{Context, Result};
use rcgen::{CertificateParams, DnType, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as RustlsError, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedPeer {
    pub device_id: String,
    pub model: String,
    pub host: String,
    pub port: u16,
    pub cert_sha256: String,
    pub cert_der_hex: String,
}

#[derive(Clone)]
pub struct Identity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    pub fingerprint_sha256: String,
}

pub fn config_dir() -> Result<PathBuf> {
    let base = dirs::config_dir().context("Cannot determine config directory")?;
    let dir = base.join("continuity");
    fs::create_dir_all(&dir)?;
    // The directory holds our private key and the pinned peer list: owner-only.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
        .with_context(|| format!("Failed to restrict permissions on {}", dir.display()))?;
    Ok(dir)
}

/// Write `data` to `path` atomically with mode 0600, regardless of the process umask.
pub fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .with_context(|| format!("Failed to create {}", tmp.display()))?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path).with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(())
}

/// Minimum number of fingerprint hex characters (64 bits) the user must confirm when pairing.
pub const MIN_PAIRING_FP_HEX: usize = 16;

/// Normalise a user-typed fingerprint ("AB:CD ef..." -> "abcdef...") and require enough of it.
pub fn normalize_pairing_fp(input: &str) -> Result<String> {
    let fp: String = input
        .chars()
        .filter(|c| !matches!(c, ':' | ' ' | '-'))
        .collect::<String>()
        .to_lowercase();
    if !fp.chars().all(|c| c.is_ascii_hexdigit()) {
        anyhow::bail!("Fingerprint must be hexadecimal");
    }
    if fp.len() < MIN_PAIRING_FP_HEX || fp.len() > 64 {
        anyhow::bail!(
            "Enter at least the first {MIN_PAIRING_FP_HEX} characters of the TLS fingerprint shown on the phone"
        );
    }
    Ok(fp)
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub fn load_or_create_identity(dir: &Path) -> Result<Identity> {
    let cert_path = dir.join("client_cert.der");
    let key_path = dir.join("client_key.pk8");

    if cert_path.exists() && key_path.exists() {
        // Tighten keys written by older builds with the ambient umask.
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600))?;
        let cert_der = fs::read(&cert_path)?;
        let key_der = fs::read(&key_path)?;
        let fingerprint_sha256 = sha256_hex(&cert_der);
        return Ok(Identity {
            cert_der,
            key_der,
            fingerprint_sha256,
        });
    }

    let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let mut params = CertificateParams::new(vec!["continuity-linux".to_string()])?;
    params
        .distinguished_name
        .push(DnType::CommonName, "ProjectContinuity Linux");
    let cert = params.self_signed(&key_pair)?;

    let cert_der = cert.der().to_vec();
    let key_der = key_pair.serialize_der();

    write_private(&key_path, &key_der)?;
    write_private(&cert_path, &cert_der)?;

    let fingerprint_sha256 = sha256_hex(&cert_der);
    Ok(Identity {
        cert_der,
        key_der,
        fingerprint_sha256,
    })
}

pub fn load_peers(dir: &Path) -> Result<HashMap<String, PinnedPeer>> {
    let path = dir.join("peers.json");
    if !path.exists() {
        return Ok(HashMap::new());
    }
    let data = fs::read_to_string(&path)?;
    let peers: HashMap<String, PinnedPeer> = serde_json::from_str(&data)?;
    Ok(peers)
}

pub fn save_peers(dir: &Path, peers: &HashMap<String, PinnedPeer>) -> Result<()> {
    let path = dir.join("peers.json");
    let data = serde_json::to_string_pretty(peers)?;
    write_private(&path, data.as_bytes())
}

#[derive(Debug)]
struct PinnedCertVerifier {
    expected_der: Option<Vec<u8>>,
    expected_fp_prefix: Option<String>,
    captured_der: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    algs: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, RustlsError> {
        let der = end_entity.as_ref();
        if let Some(ref expected) = self.expected_der {
            if der != expected.as_slice() {
                return Err(RustlsError::General(
                    "Server certificate does not match pinned peer certificate".into(),
                ));
            }
        }
        if let Some(ref prefix) = self.expected_fp_prefix {
            let fp = sha256_hex(der);
            if !fp.starts_with(&prefix.to_lowercase()) {
                return Err(RustlsError::General(format!(
                    "Server certificate fingerprint {fp} does not match expected prefix {prefix}"
                )));
            }
        }
        if let Ok(mut guard) = self.captured_der.lock() {
            *guard = Some(der.to_vec());
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, RustlsError> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, RustlsError> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

pub fn build_tls_config(
    identity: &Identity,
    expected_der: Option<Vec<u8>>,
    expected_fp_prefix: Option<String>,
) -> Result<(Arc<ClientConfig>, Arc<std::sync::Mutex<Option<Vec<u8>>>>)> {
    let captured = Arc::new(std::sync::Mutex::new(None));
    let algs = rustls::crypto::ring::default_provider().signature_verification_algorithms;
    let verifier = Arc::new(PinnedCertVerifier {
        expected_der,
        expected_fp_prefix,
        captured_der: captured.clone(),
        algs,
    });

    let cert_chain = vec![CertificateDer::from(identity.cert_der.clone())];
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key_der.clone()));

    let config = ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(cert_chain, key)?;

    Ok((Arc::new(config), captured))
}

pub fn build_quic_tls_config(
    identity: &Identity,
    expected_der: Option<Vec<u8>>,
    expected_fp_prefix: Option<String>,
) -> Result<(ClientConfig, Arc<std::sync::Mutex<Option<Vec<u8>>>>)> {
    let (arc_cfg, captured) = build_tls_config(identity, expected_der, expected_fp_prefix)?;
    let mut cfg = Arc::try_unwrap(arc_cfg).unwrap_or_else(|a| (*a).clone());
    cfg.alpn_protocols = vec![b"continuity-quic/1".to_vec()];
    Ok((cfg, captured))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_fp_accepts_formatted_input() {
        let fp = normalize_pairing_fp("AB:CD:EF:01 2345-6789 abcd").unwrap();
        assert_eq!(fp, "abcdef0123456789abcd");
    }

    #[test]
    fn pairing_fp_rejects_short_or_non_hex() {
        assert!(normalize_pairing_fp("").is_err());
        assert!(normalize_pairing_fp("abcdef01").is_err());
        assert!(normalize_pairing_fp("zzzzzzzzzzzzzzzzzz").is_err());
        assert!(normalize_pairing_fp(&"a".repeat(65)).is_err());
    }

    #[test]
    fn private_files_are_owner_only() {
        let dir = std::env::temp_dir().join(format!("continuity-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("key.pk8");
        write_private(&path, b"secret").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(fs::read(&path).unwrap(), b"secret");
        fs::remove_dir_all(&dir).unwrap();
    }
}
