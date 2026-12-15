//! SSH host key verification (Trust On First Use with explicit user consent).
//!
//! Persisted keys use the encrypted SQLite store; tests may use memory only.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::{
    error::{AppError, AppResult},
    storage::SavedStore,
};
use russh::keys::{HashAlg, PublicKey, PublicKeyOrCertificate};
use serde::{Deserialize, Serialize};

/// Identity of a server key as shown to the user and stored once trusted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyInfo {
    pub algorithm: String,
    /// `SHA256:<base64>` — the format OpenSSH displays.
    pub fingerprint: String,
}

impl HostKeyInfo {
    pub fn from_public_key(key: &PublicKey) -> Self {
        Self {
            algorithm: key.algorithm().as_str().to_owned(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        }
    }

    pub fn from_server_key(key: &PublicKeyOrCertificate) -> Self {
        match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => Self::from_public_key(key),
            PublicKeyOrCertificate::Certificate(cert) => {
                let key = PublicKey::from(cert.public_key().clone());
                Self::from_public_key(&key)
            }
        }
    }
}

/// Result of comparing a presented key against the trust store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Same algorithm and fingerprint as the stored entry.
    Trusted,
    /// No key stored for this host and algorithm: ask the user.
    Unknown,
    /// A different key is stored: block the connection.
    Mismatch { expected: HostKeyInfo },
}

pub fn verify(stored: Option<&HostKeyInfo>, presented: &HostKeyInfo) -> Verdict {
    match stored {
        None => Verdict::Unknown,
        Some(s) if s == presented => Verdict::Trusted,
        Some(s) => Verdict::Mismatch {
            expected: s.clone(),
        },
    }
}

/// Trusted host keys, keyed by `(hostname, port)`.
///
/// One entry per endpoint: a server that presents a different key, even of
/// another algorithm, is treated as a mismatch rather than silently accepted.
#[derive(Default)]
pub struct KnownHosts {
    entries: Mutex<HashMap<(String, u16), HostKeyInfo>>,
    store: Option<Arc<SavedStore>>,
}

impl KnownHosts {
    pub fn persistent(store: Arc<SavedStore>) -> Self {
        Self {
            entries: Mutex::default(),
            store: Some(store),
        }
    }

    pub fn get(&self, host: &str, port: u16) -> AppResult<Option<HostKeyInfo>> {
        let entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(key) = entries.get(&(normalize_host(host), port)) {
            return Ok(Some(key.clone()));
        }
        drop(entries);
        match &self.store {
            Some(store) => store.host_key(host, port),
            None => Ok(None),
        }
    }

    pub fn trust(&self, host: &str, port: u16, info: HostKeyInfo) -> AppResult<()> {
        if let Some(store) = &self.store {
            store.trust_host(host, port, &info)?;
        }
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if entries
            .get(&(normalize_host(host), port))
            .is_some_and(|expected| expected != &info)
        {
            return Err(AppError::HostKeyRejected(
                "a different key is already trusted for this server".into(),
            ));
        }
        entries.insert((normalize_host(host), port), info);
        Ok(())
    }
}

fn normalize_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(alg: &str, fp: &str) -> HostKeyInfo {
        HostKeyInfo {
            algorithm: alg.into(),
            fingerprint: fp.into(),
        }
    }

    #[test]
    fn unknown_when_nothing_stored() {
        assert_eq!(
            verify(None, &info("ssh-ed25519", "SHA256:a")),
            Verdict::Unknown
        );
    }

    #[test]
    fn trusted_when_identical() {
        let k = info("ssh-ed25519", "SHA256:a");
        assert_eq!(verify(Some(&k), &k), Verdict::Trusted);
    }

    #[test]
    fn mismatch_on_changed_fingerprint() {
        let stored = info("ssh-ed25519", "SHA256:a");
        let v = verify(Some(&stored), &info("ssh-ed25519", "SHA256:b"));
        assert_eq!(v, Verdict::Mismatch { expected: stored });
    }

    #[test]
    fn mismatch_on_changed_algorithm() {
        let stored = info("ssh-ed25519", "SHA256:a");
        let v = verify(Some(&stored), &info("rsa-sha2-512", "SHA256:a"));
        assert!(matches!(v, Verdict::Mismatch { .. }));
    }

    #[test]
    fn store_normalizes_hostnames() {
        let store = KnownHosts::default();
        store
            .trust("Example.COM", 22, info("ssh-ed25519", "SHA256:a"))
            .unwrap();
        assert!(store.get("example.com", 22).unwrap().is_some());
        assert!(store.get("example.com", 2222).unwrap().is_none());
        store
            .trust("[::1]", 22, info("ssh-ed25519", "SHA256:b"))
            .unwrap();
        assert!(store.get("::1", 22).unwrap().is_some());
    }
}
