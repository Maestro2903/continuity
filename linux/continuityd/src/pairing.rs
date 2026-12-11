//! QR pairing v2 (docs/PAIRING.md): the daemon shows a QR code holding its certificate
//! fingerprint and a 256-bit secret `S`; both sides then prove knowledge of `S` with HMACs
//! bound to the two TLS certificates actually seen in the QUIC handshake.

use crate::certs::Identity;
use anyhow::{anyhow, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::time::{Duration, Instant};

pub const SESSION_TTL: Duration = Duration::from_secs(300);
const LINUX_LABEL: &[u8] = b"continuity-pair-v2/linux";
const PHONE_LABEL: &[u8] = b"continuity-pair-v2/phone";

pub struct PairSession {
    secret: [u8; 32],
    /// Public, random: lets a phone holding an older QR code answer "retry" instead of failing.
    pub id: String,
    created: Instant,
}

impl PairSession {
    pub fn new() -> Result<Self> {
        let mut secret = [0u8; 32];
        getrandom::getrandom(&mut secret).map_err(|e| anyhow!("No secure randomness: {e}"))?;
        let mut id = [0u8; 8];
        getrandom::getrandom(&mut id).map_err(|e| anyhow!("No secure randomness: {e}"))?;
        Ok(Self {
            secret,
            id: hex::encode(id),
            created: Instant::now(),
        })
    }

    pub fn expired(&self) -> bool {
        self.created.elapsed() >= SESSION_TTL
    }

    pub fn remaining(&self) -> Duration {
        SESSION_TTL.saturating_sub(self.created.elapsed())
    }

    /// `continuity://pair?v=2&fp=<sha256 hex>&s=<base64url>&n=<name>&id=<16 hex>`
    pub fn qr_uri(&self, identity: &Identity, name: &str) -> String {
        format!(
            "continuity://pair?v=2&fp={}&s={}&n={}&id={}",
            identity.fingerprint_sha256,
            URL_SAFE_NO_PAD.encode(self.secret),
            percent_encode(name),
            self.id
        )
    }

    /// Proof that Linux knows `S`: HMAC(S, label || C_L || C_P).
    pub fn linux_proof(&self, linux_cert: &[u8], phone_cert: &[u8]) -> Vec<u8> {
        self.mac(LINUX_LABEL, linux_cert, phone_cert)
            .finalize()
            .into_bytes()
            .to_vec()
    }

    /// Constant-time check of the phone's proof.
    pub fn phone_proof_valid(&self, linux_cert: &[u8], phone_cert: &[u8], proof: &[u8]) -> bool {
        self.mac(PHONE_LABEL, linux_cert, phone_cert)
            .verify_slice(proof)
            .is_ok()
    }

    fn mac(&self, label: &[u8], linux_cert: &[u8], phone_cert: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("HMAC takes any key length");
        mac.update(label);
        mac.update(linux_cert);
        mac.update(phone_cert);
        mac
    }
}

impl Drop for PairSession {
    fn drop(&mut self) {
        for b in self.secret.iter_mut() {
            // Volatile so the wipe is not optimised away.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The name the phone shows for this computer.
pub fn local_name() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "Linux computer".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(secret: [u8; 32]) -> PairSession {
        PairSession {
            secret,
            id: "0123456789abcdef".into(),
            created: Instant::now(),
        }
    }

    #[test]
    fn proofs_bind_both_certificates_and_roles() {
        let s = session([7u8; 32]);
        let linux = s.linux_proof(b"linux-cert", b"phone-cert");
        assert_eq!(linux.len(), 32);
        // A different certificate on either side changes the proof.
        assert_ne!(linux, s.linux_proof(b"mitm-cert", b"phone-cert"));
        assert_ne!(linux, s.linux_proof(b"linux-cert", b"mitm-cert"));
        // A Linux proof is never accepted as a phone proof.
        assert!(!s.phone_proof_valid(b"linux-cert", b"phone-cert", &linux));
        // A different secret never verifies.
        let phone = session([7u8; 32]).mac(PHONE_LABEL, b"linux-cert", b"phone-cert").finalize().into_bytes();
        assert!(s.phone_proof_valid(b"linux-cert", b"phone-cert", &phone));
        assert!(!session([8u8; 32]).phone_proof_valid(b"linux-cert", b"phone-cert", &phone));
    }

    #[test]
    fn matches_reference_hmac() {
        // HMAC-SHA256(key=32x0x01, "continuity-pair-v2/linux" || "L" || "P"), computed independently
        // with: python3 -c "import hmac,hashlib;print(hmac.new(b'\x01'*32,b'continuity-pair-v2/linuxLP',hashlib.sha256).hexdigest())"
        let s = session([1u8; 32]);
        assert_eq!(
            hex::encode(s.linux_proof(b"L", b"P")),
            "1899b851658fc6cbd143754ffdcde0176f64cf55396a99da17051828524f8884"
        );
    }

    #[test]
    fn uri_is_well_formed() {
        let id = Identity {
            cert_der: vec![],
            key_der: vec![],
            fingerprint_sha256: "ab".repeat(32),
        };
        let uri = session([0xffu8; 32]).qr_uri(&id, "maestro box/1");
        assert!(uri.starts_with(&format!("continuity://pair?v=2&fp={}&s=", "ab".repeat(32))));
        assert!(uri.ends_with("&n=maestro%20box%2F1&id=0123456789abcdef"));
        let s = uri.split("&s=").nth(1).unwrap().split('&').next().unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(s).unwrap(), vec![0xffu8; 32]);
    }
}
