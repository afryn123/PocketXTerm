//! Signed package repository format shared by the `afr` client (on the
//! phone) and the `afr-repo` publisher (on the maintainer's PC).
//!
//! Layout of one repository (uploaded as-is, e.g. to `stable/` in R2):
//!
//! ```text
//! index.json        exact bytes that were signed
//! index.json.sig    {"key_id": "...", "signature": "<base64 ed25519>"}
//! pool/j/jq/jq_1.7.1-1_aarch64.tar.zst
//! ```
//!
//! Trust model: the client embeds the maintainer's public key(s). The index is
//! accepted only if its signature verifies and it has not expired; each
//! archive is accepted only if its SHA-256 and size match the signed index.
//! Whoever can write to the bucket still cannot ship code the phone will run.

pub mod archive;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Version of this file format. Clients refuse other values.
pub const FORMAT: u32 = 1;
/// The only architecture published so far.
pub const ARCH: &str = "aarch64";
/// Fixed install prefix compiled into every package.
pub const PREFIX: &str = "/data/data/com.pocketxterm.local/files/usr";
/// Upper bounds that keep a hostile mirror from exhausting the phone.
pub const MAX_INDEX_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_SIG_BYTES: usize = 4 * 1024;
/// Tolerated clock difference between the signer and the phone.
pub const CLOCK_SKEW_SECS: u64 = 10 * 60;

/// Text form of a public key: this prefix, then standard base64.
pub const PUBLIC_PREFIX: &str = "afr-ed25519:";
const SECRET_PREFIX: &str = "afr-ed25519-secret:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Signature or key material is malformed or does not verify.
    BadSignature,
    /// The index was signed by a key this client does not trust.
    UnknownKey(String),
    /// The index is older than its `valid_until` (possible replay/freeze).
    Expired,
    /// The index claims to be signed in the future.
    FromFuture,
    Malformed(String),
    MissingPackage(String),
    DependencyCycle(String),
    UnsafePath(String),
    /// The package archive is corrupt or contains something not allowed.
    Archive(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadSignature => f.write_str("repository signature is invalid"),
            Error::UnknownKey(id) => write!(f, "repository is signed by an untrusted key ({id})"),
            Error::Expired => f.write_str("repository index has expired; run `afr update` later or ask the maintainer to re-sign it"),
            Error::FromFuture => f.write_str("repository index is dated in the future; check the phone clock"),
            Error::Malformed(why) => write!(f, "repository index is malformed: {why}"),
            Error::MissingPackage(name) => write!(f, "package not found: {name}"),
            Error::DependencyCycle(name) => write!(f, "dependency cycle involving {name}"),
            Error::UnsafePath(path) => write!(f, "unsafe path in package archive: {path}"),
            Error::Archive(why) => write!(f, "package archive rejected: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// For callers that report errors as plain text (the `afr` client).
impl From<Error> for String {
    fn from(error: Error) -> String {
        error.to_string()
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn malformed(why: impl Into<String>) -> Error {
    Error::Malformed(why.into())
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub format: u32,
    /// Channel name, e.g. `stable`.
    pub repo: String,
    pub arch: String,
    /// Unix seconds when the index was signed.
    pub generated: u64,
    /// Unix seconds after which clients refuse the index.
    pub valid_until: u64,
    pub packages: BTreeMap<String, Package>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub version: String,
    #[serde(default)]
    pub depends: Vec<String>,
    /// Relative to the repository root; always [`archive_path`].
    pub path: String,
    /// Lowercase hex SHA-256 of the archive file.
    pub sha256: String,
    /// Archive size in bytes.
    pub size: u64,
    /// Sum of the regular file sizes after extraction.
    pub installed_size: u64,
    pub license: String,
    pub description: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SignatureFile {
    pub key_id: String,
    pub signature: String,
}

impl Package {
    /// Whether `bytes` is exactly the archive this entry describes.
    pub fn matches(&self, bytes: &[u8]) -> bool {
        bytes.len() as u64 == self.size && sha256_hex(bytes) == self.sha256
    }
}

impl Index {
    pub fn new(repo: &str) -> Self {
        Self {
            format: FORMAT,
            repo: repo.to_owned(),
            arch: ARCH.to_owned(),
            generated: 0,
            valid_until: 0,
            packages: BTreeMap::new(),
        }
    }

    /// Structural checks shared by signing and verification.
    pub fn validate(&self) -> Result<()> {
        if self.format != FORMAT {
            return Err(malformed(format!("unsupported format {}", self.format)));
        }
        if self.arch != ARCH {
            return Err(malformed(format!(
                "architecture {} is not {ARCH}",
                self.arch
            )));
        }
        check_name(&self.repo).map_err(|_| malformed("invalid repository name"))?;
        if self.valid_until <= self.generated {
            return Err(malformed("valid_until must be after generated"));
        }
        for (name, package) in &self.packages {
            check_name(name)?;
            check_version(&package.version)?;
            if package.path != archive_path(name, &package.version) {
                return Err(malformed(format!("{name}: unexpected archive path")));
            }
            if package.sha256.len() != 64
                || !package
                    .sha256
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                return Err(malformed(format!(
                    "{name}: sha256 must be 64 lowercase hex digits"
                )));
            }
            if package.size == 0 {
                return Err(malformed(format!("{name}: empty archive")));
            }
            if package.description.len() > 200 || package.license.len() > 100 {
                return Err(malformed(format!(
                    "{name}: description or license is too long"
                )));
            }
            let mut seen = BTreeSet::new();
            for dependency in &package.depends {
                check_name(dependency)?;
                if dependency == name || !seen.insert(dependency) {
                    return Err(malformed(format!(
                        "{name}: invalid dependency {dependency}"
                    )));
                }
                if !self.packages.contains_key(dependency) {
                    return Err(Error::MissingPackage(format!(
                        "{dependency} (needed by {name})"
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Package and repository names: `[a-z0-9][a-z0-9+._-]{0,63}`.
pub fn check_name(name: &str) -> Result<()> {
    let bytes = name.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase() | bytes[0].is_ascii_digit()
        && bytes.iter().all(|&b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'.' | b'_' | b'-')
        });
    if ok {
        Ok(())
    } else {
        Err(malformed(format!("invalid package name {name:?}")))
    }
}

/// Versions: `upstream[-revision]`, starting with a digit, no epochs.
pub fn check_version(version: &str) -> Result<()> {
    let bytes = version.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_digit()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'~' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(malformed(format!("invalid version {version:?}")))
    }
}

/// Canonical archive location inside the repository.
pub fn archive_path(name: &str, version: &str) -> String {
    let shard = &name[..1];
    format!("pool/{shard}/{name}/{name}_{version}_{ARCH}.tar.zst")
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Lowercase hex, as used for `sha256` in the index.
pub fn hex(bytes: &[u8]) -> String {
    use fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

// ---------------------------------------------------------------- keys

/// Short identifier of a public key: first 8 bytes of its SHA-256.
pub fn key_id(key: &VerifyingKey) -> String {
    hex(&Sha256::digest(key.as_bytes())[..8])
}

pub fn public_key_to_text(key: &VerifyingKey) -> String {
    format!("{PUBLIC_PREFIX}{}", STANDARD.encode(key.as_bytes()))
}

/// `prefix` followed by base64 of exactly 32 bytes.
fn key_bytes(text: &str, prefix: &str) -> Result<[u8; 32]> {
    let raw = text
        .trim()
        .strip_prefix(prefix)
        .ok_or(Error::BadSignature)?;
    STANDARD
        .decode(raw)
        .map_err(|_| Error::BadSignature)?
        .try_into()
        .map_err(|_| Error::BadSignature)
}

pub fn public_key_from_text(text: &str) -> Result<VerifyingKey> {
    VerifyingKey::from_bytes(&key_bytes(text, PUBLIC_PREFIX)?).map_err(|_| Error::BadSignature)
}

pub fn secret_key_to_text(key: &SigningKey) -> String {
    format!("{SECRET_PREFIX}{}", STANDARD.encode(key.to_bytes()))
}

pub fn secret_key_from_text(text: &str) -> Result<SigningKey> {
    let mut bytes = key_bytes(text, SECRET_PREFIX)?;
    let key = SigningKey::from_bytes(&bytes);
    bytes.fill(0);
    Ok(key)
}

// ------------------------------------------------------- sign / verify

/// Serializes and signs an index. Returns `(index.json, index.json.sig)`.
pub fn sign_index(index: &Index, key: &SigningKey) -> Result<(Vec<u8>, Vec<u8>)> {
    index.validate()?;
    let mut bytes = serde_json::to_vec_pretty(index).map_err(|e| malformed(e.to_string()))?;
    bytes.push(b'\n');
    let signature = key.sign(&bytes);
    let file = SignatureFile {
        key_id: key_id(&key.verifying_key()),
        signature: STANDARD.encode(signature.to_bytes()),
    };
    let mut sig = serde_json::to_vec_pretty(&file).map_err(|e| malformed(e.to_string()))?;
    sig.push(b'\n');
    Ok((bytes, sig))
}

/// Verifies `index.json` against `index.json.sig` with one of the trusted
/// keys, then checks structure and freshness. `now` is Unix seconds.
pub fn verify_index(index: &[u8], sig: &[u8], trusted: &[VerifyingKey], now: u64) -> Result<Index> {
    let parsed = verify_signature(index, sig, trusted)?;
    if parsed.generated > now + CLOCK_SKEW_SECS {
        return Err(Error::FromFuture);
    }
    if parsed.valid_until <= now {
        return Err(Error::Expired);
    }
    Ok(parsed)
}

/// Signature and structure only, ignoring freshness. For facts that stay
/// true after expiry, such as when a previously trusted index was signed.
/// Never use it to decide what to install.
pub fn verify_signature(index: &[u8], sig: &[u8], trusted: &[VerifyingKey]) -> Result<Index> {
    if index.len() > MAX_INDEX_BYTES {
        return Err(malformed("index is too large"));
    }
    if sig.len() > MAX_SIG_BYTES {
        return Err(Error::BadSignature);
    }
    let file: SignatureFile = serde_json::from_slice(sig).map_err(|_| Error::BadSignature)?;
    let key = trusted
        .iter()
        .find(|k| key_id(k) == file.key_id)
        .ok_or_else(|| Error::UnknownKey(file.key_id.clone()))?;
    let raw: [u8; 64] = STANDARD
        .decode(&file.signature)
        .map_err(|_| Error::BadSignature)?
        .try_into()
        .map_err(|_| Error::BadSignature)?;
    key.verify_strict(index, &Signature::from_bytes(&raw))
        .map_err(|_| Error::BadSignature)?;
    // Only signed bytes are parsed from here on.
    let parsed: Index = serde_json::from_slice(index).map_err(|e| malformed(e.to_string()))?;
    parsed.validate()?;
    Ok(parsed)
}

// ------------------------------------------------------------ versions

/// Debian-style version comparison (`dpkg --compare-versions`), without
/// epochs: `~` sorts before everything, so `1.0~rc1 < 1.0 < 1.0-1`.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    // `upstream-revision`; without a dash the revision is empty.
    let (au, ar) = a.rsplit_once('-').unwrap_or((a, ""));
    let (bu, br) = b.rsplit_once('-').unwrap_or((b, ""));
    compare_part(au.as_bytes(), bu.as_bytes())
        .then_with(|| compare_part(ar.as_bytes(), br.as_bytes()))
}

fn order(c: Option<u8>) -> i32 {
    match c {
        None => 0,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => c as i32,
        Some(b'~') => -1,
        Some(c) => c as i32 + 256,
    }
}

fn compare_part(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    let digit = |s: &[u8], k: usize| s.get(k).is_some_and(|c| c.is_ascii_digit());
    while i < a.len() || j < b.len() {
        while (i < a.len() && !digit(a, i)) || (j < b.len() && !digit(b, j)) {
            let (ac, bc) = (order(a.get(i).copied()), order(b.get(j).copied()));
            if ac != bc {
                return ac.cmp(&bc);
            }
            i += 1;
            j += 1;
        }
        while a.get(i) == Some(&b'0') {
            i += 1;
        }
        while b.get(j) == Some(&b'0') {
            j += 1;
        }
        let mut first = Ordering::Equal;
        while digit(a, i) && digit(b, j) {
            if first == Ordering::Equal {
                first = a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
        if digit(a, i) {
            return Ordering::Greater;
        }
        if digit(b, j) {
            return Ordering::Less;
        }
        if first != Ordering::Equal {
            return first;
        }
    }
    Ordering::Equal
}

// --------------------------------------------------------- dependencies

/// Packages to install, dependencies first, for `requested` given what is
/// already `installed` (name -> version). Installed packages that are older
/// than the index are included as upgrades.
pub fn install_plan(
    index: &Index,
    requested: &[&str],
    installed: &BTreeMap<String, String>,
) -> Result<Vec<String>> {
    fn visit(
        index: &Index,
        name: &str,
        installed: &BTreeMap<String, String>,
        visiting: &mut BTreeSet<String>,
        done: &mut BTreeSet<String>,
        plan: &mut Vec<String>,
    ) -> Result<()> {
        if done.contains(name) {
            return Ok(());
        }
        let package = index
            .packages
            .get(name)
            .ok_or_else(|| Error::MissingPackage(name.to_owned()))?;
        if !visiting.insert(name.to_owned()) {
            return Err(Error::DependencyCycle(name.to_owned()));
        }
        for dependency in &package.depends {
            visit(index, dependency, installed, visiting, done, plan)?;
        }
        visiting.remove(name);
        done.insert(name.to_owned());
        let current = installed.get(name);
        if current.is_none_or(|v| compare_versions(&package.version, v) == Ordering::Greater) {
            plan.push(name.to_owned());
        }
        Ok(())
    }
    let (mut visiting, mut done, mut plan) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
    for name in requested {
        visit(index, name, installed, &mut visiting, &mut done, &mut plan)?;
    }
    Ok(plan)
}

// ------------------------------------------------------ archive safety

/// Normalizes a tar entry name to a relative path inside the prefix.
/// Rejects absolute paths, `..`, NUL and backslashes.
pub fn archive_entry_path(raw: &str) -> Result<String> {
    let unsafe_path = || Error::UnsafePath(raw.to_owned());
    if raw.starts_with('/') || raw.contains('\\') || raw.contains('\0') {
        return Err(unsafe_path());
    }
    let mut parts = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(unsafe_path()),
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err(unsafe_path());
    }
    Ok(parts.join("/"))
}

/// Checks that a symlink stored at `entry` (relative to the prefix) cannot
/// point outside the prefix. Absolute targets must live under [`PREFIX`].
pub fn check_symlink(entry: &str, target: &str) -> Result<()> {
    let unsafe_link = || Error::UnsafePath(format!("{entry} -> {target}"));
    if target.is_empty() || target.contains('\0') || target.contains('\\') {
        return Err(unsafe_link());
    }
    let mut stack: Vec<&str> = if let Some(rest) = target.strip_prefix(PREFIX) {
        if !(rest.is_empty() || rest.starts_with('/')) {
            return Err(unsafe_link());
        }
        Vec::new()
    } else if target.starts_with('/') {
        return Err(unsafe_link());
    } else {
        let mut dir: Vec<&str> = entry.split('/').collect();
        dir.pop();
        dir
    };
    let relative = target.strip_prefix(PREFIX).unwrap_or(target);
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                stack.pop().ok_or_else(unsafe_link)?;
            }
            other => stack.push(other),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
