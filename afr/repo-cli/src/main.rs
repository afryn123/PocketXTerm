//! `afr-repo`: maintainer tool for afr package repositories.
//!
//! ```text
//! afr-repo keygen --out afr-signing.key          # once, keep it offline
//! afr-repo add    --repo ./stable --name jq --version 1.7.1-1 \
//!                 --license MIT --description "JSON processor" jq.tar.zst
//! afr-repo sign   --repo ./stable --key afr-signing.key
//! afr-repo verify --repo ./stable --pubkey afr-ed25519:...
//! ```
//!
//! `add`/`remove` edit `index.draft.json` (never uploaded). `sign` writes
//! `index.json` + `index.json.sig`. Upload `pool/` first, the index last.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use afr_format::{self as format, Index, Package};
use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use ed25519_dalek::SigningKey;

const DRAFT: &str = "index.draft.json";
const MAX_ENTRIES: usize = 100_000;

#[derive(Parser)]
#[command(version, about = "Build, sign and verify afr package repositories")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a new signing key. Store the file offline; publish only the public key.
    Keygen {
        #[arg(long)]
        out: PathBuf,
    },
    /// Pack a directory laid out like the install prefix (bin/, lib/, ...)
    /// into a reproducible .tar.zst.
    Pack { dir: PathBuf, out: PathBuf },
    /// Add or replace a package version in the draft index.
    Add {
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        name: String,
        #[arg(long)]
        version: String,
        #[arg(long)]
        license: String,
        #[arg(long)]
        description: String,
        /// Comma-separated package names.
        #[arg(long, value_delimiter = ',')]
        depends: Vec<String>,
        /// A .tar.zst whose entries are relative to the install prefix.
        archive: PathBuf,
    },
    /// Remove a package from the draft index (its archive stays in pool/).
    Remove {
        #[arg(long)]
        repo: PathBuf,
        name: String,
    },
    /// Sign the draft as index.json + index.json.sig.
    Sign {
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        key: PathBuf,
        #[arg(long, default_value_t = 30)]
        valid_days: u64,
        #[arg(long, default_value = "stable")]
        channel: String,
    },
    /// Verify index.json exactly like the phone does, plus every archive.
    Verify {
        #[arg(long)]
        repo: PathBuf,
        /// `afr-ed25519:...` text, or a path to a file containing it.
        #[arg(long)]
        pubkey: String,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Keygen { out } => keygen(&out),
        Command::Pack { dir, out } => {
            let bytes = pack(&dir)?;
            let installed = inspect_archive(&bytes)?;
            fs::write(&out, &bytes).with_context(|| format!("writing {}", out.display()))?;
            println!(
                "packed {} ({} bytes, {installed} installed)",
                out.display(),
                bytes.len()
            );
            Ok(())
        }
        Command::Add {
            repo,
            name,
            version,
            license,
            description,
            depends,
            archive,
        } => add(
            &repo,
            &name,
            &version,
            &license,
            &description,
            depends,
            &archive,
        ),
        Command::Remove { repo, name } => {
            let mut draft = load_draft(&repo)?;
            if draft.packages.remove(&name).is_none() {
                bail!("{name} is not in the draft index");
            }
            save_draft(&repo, &draft)?;
            println!("removed {name} from {DRAFT}; run `afr-repo sign` to publish the change");
            Ok(())
        }
        Command::Sign {
            repo,
            key,
            valid_days,
            channel,
        } => sign(&repo, &key, valid_days, &channel),
        Command::Verify { repo, pubkey } => verify(&repo, &pubkey),
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn keygen(out: &Path) -> Result<()> {
    if out.exists() {
        bail!(
            "{} already exists; refusing to overwrite a signing key",
            out.display()
        );
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| anyhow::anyhow!("random generator failed: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    seed.fill(0);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    let mut file = options
        .open(out)
        .with_context(|| format!("creating {}", out.display()))?;
    writeln!(file, "{}", format::secret_key_to_text(&key))?;
    let public = key.verifying_key();
    println!(
        "secret key written to {} (keep it offline, never commit or upload it)",
        out.display()
    );
    println!("key id:     {}", format::key_id(&public));
    println!("public key: {}", format::public_key_to_text(&public));
    Ok(())
}

fn load_draft(repo: &Path) -> Result<Index> {
    let path = repo.join(DRAFT);
    if !path.exists() {
        return Ok(Index::new("stable"));
    }
    let text = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&text).with_context(|| format!("parsing {}", path.display()))
}

fn save_draft(repo: &Path, draft: &Index) -> Result<()> {
    fs::create_dir_all(repo)?;
    let mut bytes = serde_json::to_vec_pretty(draft)?;
    bytes.push(b'\n');
    fs::write(repo.join(DRAFT), bytes)?;
    Ok(())
}

/// Executable if it is an ELF binary or a `#!` script. Used where the file
/// system has no exec bit (Windows); Unix keeps the real mode.
#[cfg_attr(unix, allow(dead_code))]
fn looks_executable(path: &Path) -> bool {
    let mut head = [0u8; 4];
    fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .map(|n| head[..n].starts_with(b"\x7fELF") || head[..n].starts_with(b"#!"))
        .unwrap_or(false)
}

/// Deterministic tar.zst of `dir`: sorted entries, zero timestamps/owners,
/// modes normalized to 0755/0644.
fn pack(dir: &Path) -> Result<Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            out.push(path.strip_prefix(root)?.to_path_buf());
            if entry.file_type()?.is_dir() {
                walk(root, &path, out)?;
            }
        }
        Ok(())
    }
    let mut paths = Vec::new();
    walk(dir, dir, &mut paths).with_context(|| format!("reading {}", dir.display()))?;
    let mut builder = tar::Builder::new(Vec::new());
    for relative in paths {
        let name = relative
            .to_str()
            .context("non-UTF-8 file name")?
            .replace('\\', "/");
        let full = dir.join(&relative);
        let meta = fs::symlink_metadata(&full)?;
        let mut header = tar::Header::new_gnu();
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&full)?;
            let target = target
                .to_str()
                .context("non-UTF-8 link")?
                .replace('\\', "/");
            format::check_symlink(&name, &target)?;
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_mode(0o777);
            header.set_size(0);
            builder.append_link(&mut header, &name, &target)?;
        } else if meta.is_dir() {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o755);
            header.set_size(0);
            builder.append_data(&mut header, &name, std::io::empty())?;
        } else {
            #[cfg(unix)]
            let executable = {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let executable = looks_executable(&full);
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(if executable { 0o755 } else { 0o644 });
            header.set_size(meta.len());
            builder.append_data(&mut header, &name, fs::File::open(&full)?)?;
        }
    }
    let tar = builder.into_inner()?;
    Ok(zstd::encode_all(&tar[..], 19)?)
}

/// Reads a .tar.zst and checks every entry; returns the installed size.
fn inspect_archive(bytes: &[u8]) -> Result<u64> {
    let decoder = zstd::stream::read::Decoder::new(bytes).context("not a zstd stream")?;
    let mut archive = tar::Archive::new(decoder);
    let (mut installed, mut count, mut files) = (0u64, 0usize, 0usize);
    for entry in archive.entries().context("not a tar archive")? {
        let mut entry = entry.context("corrupt tar entry")?;
        count += 1;
        if count > MAX_ENTRIES {
            bail!("archive has more than {MAX_ENTRIES} entries");
        }
        let raw = String::from_utf8(entry.path_bytes().into_owned()).context("non-UTF-8 path")?;
        let path = format::archive_entry_path(&raw)?;
        use tar::EntryType::*;
        match entry.header().entry_type() {
            Regular | Continuous => {
                installed += entry.size();
                files += 1;
                std::io::copy(&mut entry, &mut std::io::sink())?;
            }
            Directory => {}
            Symlink => {
                let target = entry.link_name_bytes().context("symlink without target")?;
                format::check_symlink(
                    &path,
                    std::str::from_utf8(&target).context("non-UTF-8 link")?,
                )?;
            }
            Link => {
                let target = entry
                    .link_name_bytes()
                    .context("hard link without target")?;
                format::archive_entry_path(
                    std::str::from_utf8(&target).context("non-UTF-8 link")?,
                )?;
            }
            other => bail!("{path}: unsupported entry type {other:?} (devices, fifos, ...)"),
        }
    }
    if files == 0 {
        bail!("archive contains no files");
    }
    Ok(installed)
}

fn add(
    repo: &Path,
    name: &str,
    version: &str,
    license: &str,
    description: &str,
    depends: Vec<String>,
    archive: &Path,
) -> Result<()> {
    format::check_name(name)?;
    format::check_version(version)?;
    let bytes = fs::read(archive).with_context(|| format!("reading {}", archive.display()))?;
    let installed_size =
        inspect_archive(&bytes).with_context(|| format!("checking {}", archive.display()))?;
    let sha256 = format::sha256_hex(&bytes);
    let relative = format::archive_path(name, version);
    let target = repo.join(&relative);
    // Published archives are immutable: a version can never change content.
    if target.exists() {
        if format::sha256_hex(&fs::read(&target)?) != sha256 {
            bail!("{relative} already exists with different content; bump the revision instead");
        }
    } else {
        fs::create_dir_all(target.parent().expect("pool path has a parent"))?;
        fs::write(&target, &bytes)?;
    }
    let mut draft = load_draft(repo)?;
    draft.packages.insert(
        name.to_owned(),
        Package {
            version: version.to_owned(),
            depends: depends.into_iter().filter(|d| !d.is_empty()).collect(),
            path: relative.clone(),
            sha256,
            size: bytes.len() as u64,
            installed_size,
            license: license.to_owned(),
            description: description.to_owned(),
        },
    );
    save_draft(repo, &draft)?;
    println!(
        "added {name} {version} ({} bytes, {installed_size} installed) -> {relative}",
        bytes.len()
    );
    let missing: Vec<_> = draft.packages[name]
        .depends
        .iter()
        .filter(|d| !draft.packages.contains_key(*d))
        .collect();
    if !missing.is_empty() {
        println!("note: dependencies not in the repository yet: {missing:?} (signing will fail until added)");
    }
    Ok(())
}

fn sign(repo: &Path, key: &Path, valid_days: u64, channel: &str) -> Result<()> {
    if !(1..=365).contains(&valid_days) {
        bail!("--valid-days must be between 1 and 365");
    }
    let text = fs::read_to_string(key).with_context(|| format!("reading {}", key.display()))?;
    let key = format::secret_key_from_text(&text).context("not an afr signing key")?;
    let mut index = load_draft(repo)?;
    index.repo = channel.to_owned();
    index.generated = now();
    index.valid_until = index.generated + valid_days * 86_400;
    for (name, package) in &index.packages {
        let bytes = fs::read(repo.join(&package.path))
            .with_context(|| format!("{name}: archive missing"))?;
        if format::sha256_hex(&bytes) != package.sha256 || bytes.len() as u64 != package.size {
            bail!("{name}: archive does not match the draft index");
        }
    }
    let (bytes, sig) = format::sign_index(&index, &key)?;
    // Self-check with the derived public key before anything is written.
    format::verify_index(&bytes, &sig, &[key.verifying_key()], now())?;
    fs::write(repo.join("index.json"), &bytes)?;
    fs::write(repo.join("index.json.sig"), &sig)?;
    println!(
        "signed {} packages with key {} (valid {valid_days} days); upload pool/ first, then index.json and index.json.sig",
        index.packages.len(),
        format::key_id(&key.verifying_key())
    );
    Ok(())
}

fn verify(repo: &Path, pubkey: &str) -> Result<()> {
    let text = if pubkey.starts_with("afr-ed25519:") {
        pubkey.to_owned()
    } else {
        fs::read_to_string(pubkey).with_context(|| format!("reading {pubkey}"))?
    };
    let key = format::public_key_from_text(&text).context("not an afr public key")?;
    let mut index_bytes = Vec::new();
    fs::File::open(repo.join("index.json"))?.read_to_end(&mut index_bytes)?;
    let sig = fs::read(repo.join("index.json.sig"))?;
    let index = format::verify_index(&index_bytes, &sig, &[key], now())?;
    let mut problems = BTreeMap::new();
    for (name, package) in &index.packages {
        match fs::read(repo.join(&package.path)) {
            Ok(bytes)
                if format::sha256_hex(&bytes) == package.sha256
                    && bytes.len() as u64 == package.size =>
            {
                if let Err(e) = inspect_archive(&bytes) {
                    problems.insert(name.clone(), format!("{e:#}"));
                }
            }
            Ok(_) => {
                problems.insert(name.clone(), "checksum or size mismatch".into());
            }
            Err(e) => {
                problems.insert(name.clone(), format!("missing archive: {e}"));
            }
        }
    }
    let days_left = index.valid_until.saturating_sub(now()) / 86_400;
    println!(
        "index OK: {} packages, channel {}, expires in {days_left} days",
        index.packages.len(),
        index.repo
    );
    for (name, package) in &index.packages {
        let status = problems.get(name).map(String::as_str).unwrap_or("ok");
        println!("  {name} {} [{status}]", package.version);
    }
    if !problems.is_empty() {
        bail!("{} archive(s) failed verification", problems.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_zst(entries: &[(&str, tar::EntryType, &[u8], Option<&str>)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, kind, data, link) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            if let Some(link) = link {
                header.set_link_name(link).unwrap();
            }
            // Bypass tar's own path sanitizing so hostile names can be tested.
            let name = path.as_bytes();
            header.as_old_mut().name[..name.len()].copy_from_slice(name);
            header.set_cksum();
            builder.append(&header, *data).unwrap();
        }
        zstd::encode_all(&builder.into_inner().unwrap()[..], 3).unwrap()
    }

    #[test]
    fn inspects_good_archive_and_rejects_escapes() {
        use tar::EntryType::*;
        let good = tar_zst(&[
            ("bin", Directory, b"", None),
            ("bin/jq", Regular, b"\x7fELF....", None),
            ("bin/jq-link", Symlink, b"", Some("jq")),
        ]);
        assert_eq!(inspect_archive(&good).unwrap(), 8);

        for bad in [
            tar_zst(&[("../evil", Regular, b"x", None)]),
            tar_zst(&[("bin/x", Symlink, b"", Some("/system/bin/sh"))]),
            tar_zst(&[("bin/x", Symlink, b"", Some("../../../shared_prefs"))]),
            tar_zst(&[("dev", Char, b"", None)]),
            tar_zst(&[("bin", Directory, b"", None)]),
        ] {
            assert!(inspect_archive(&bad).is_err());
        }
        assert!(inspect_archive(b"not zstd").is_err());
    }

    #[test]
    fn add_sign_verify_and_immutability() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("stable");
        let key_path = dir.path().join("k.key");
        keygen(&key_path).unwrap();
        assert!(keygen(&key_path).is_err(), "must not overwrite a key");
        let key = format::secret_key_from_text(&fs::read_to_string(&key_path).unwrap()).unwrap();
        let public = format::public_key_to_text(&key.verifying_key());

        let archive = dir.path().join("jq.tar.zst");
        fs::write(
            &archive,
            tar_zst(&[("bin/jq", tar::EntryType::Regular, b"jq-binary", None)]),
        )
        .unwrap();
        add(
            &repo,
            "jq",
            "1.7.1-1",
            "MIT",
            "JSON processor",
            vec![],
            &archive,
        )
        .unwrap();
        sign(&repo, &key_path, 30, "stable").unwrap();
        verify(&repo, &public).unwrap();

        // pack() is reproducible: same tree, same bytes.
        let tree = dir.path().join("tree");
        fs::create_dir_all(tree.join("bin")).unwrap();
        fs::write(tree.join("bin/tool"), b"#!/bin/sh\necho hi\n").unwrap();
        fs::write(tree.join("README"), b"text").unwrap();
        let first = pack(&tree).unwrap();
        assert_eq!(first, pack(&tree).unwrap());
        assert_eq!(inspect_archive(&first).unwrap(), 22);

        // Same version, different bytes: refused.
        fs::write(
            &archive,
            tar_zst(&[("bin/jq", tar::EntryType::Regular, b"other", None)]),
        )
        .unwrap();
        assert!(add(
            &repo,
            "jq",
            "1.7.1-1",
            "MIT",
            "JSON processor",
            vec![],
            &archive
        )
        .is_err());

        // A tampered archive in the bucket fails verification.
        let pool = repo.join(format::archive_path("jq", "1.7.1-1"));
        fs::write(&pool, b"tampered").unwrap();
        assert!(verify(&repo, &public).is_err());

        // A missing dependency blocks signing.
        let lib = dir.path().join("x.tar.zst");
        fs::write(
            &lib,
            tar_zst(&[("bin/x", tar::EntryType::Regular, b"x", None)]),
        )
        .unwrap();
        add(
            &repo,
            "x",
            "1.0-1",
            "MIT",
            "needs y",
            vec!["y".into()],
            &lib,
        )
        .unwrap();
        assert!(sign(&repo, &key_path, 30, "stable").is_err());
    }
}
