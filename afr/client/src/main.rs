//! `afr`: package manager for the PocketXterm local terminal.
//!
//! Installs signed packages from the afr repository into the companion's
//! prefix ([`afr_format::PREFIX`]). Nothing runs as root: there is no root.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use afr_format::{self as format, Index};
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

const DEFAULT_REPO: &str = "https://pxterm-pkgs.afriyan.my.id/stable/";
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

type Result<T> = std::result::Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Downloads `url`, refusing bodies larger than `max` bytes.
type Fetch = dyn Fn(&str, u64) -> Result<Vec<u8>>;

struct Ctx {
    root: PathBuf,
    repo: String,
    keys: Vec<VerifyingKey>,
    fetch: Box<Fetch>,
    assume_yes: bool,
    now: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Manifest {
    version: String,
    #[serde(default)]
    depends: Vec<String>,
    /// Files and symlinks, relative to the prefix.
    files: Vec<String>,
}

fn trusted_keys() -> Vec<VerifyingKey> {
    #[allow(unused_mut)]
    let mut keys = vec![
        format::public_key_from_text(include_str!("../../keys/stable.pub"))
            .expect("keys/stable.pub is valid (checked by afr-format tests)"),
    ];
    #[cfg(feature = "dev-key")]
    keys.push(
        format::public_key_from_text(include_str!("../../keys/dev.pub")).expect("keys/dev.pub"),
    );
    keys
}

/// Only HTTPS, or plain HTTP to this device (for local testing through
/// `adb reverse`). The signature protects content either way.
fn repo_url() -> Result<String> {
    let mut url = std::env::var("AFR_REPO").unwrap_or_else(|_| DEFAULT_REPO.to_owned());
    if !url.ends_with('/') {
        url.push('/');
    }
    let local = [
        "http://127.0.0.1:",
        "http://localhost:",
        "http://127.0.0.1/",
        "http://localhost/",
    ];
    if url.starts_with("https://") || local.iter().any(|p| url.starts_with(p)) {
        Ok(url)
    } else {
        Err(format!(
            "AFR_REPO must be an https:// URL (or http://127.0.0.1 for testing): {url}"
        ))
    }
}

fn http_fetch(url: &str, max: u64) -> Result<Vec<u8>> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .user_agent(concat!("afr/", env!("CARGO_PKG_VERSION")))
        .build();
    let response = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(404, _) => format!("not found: {url}"),
        ureq::Error::Status(code, _) => format!("{url}: HTTP {code}"),
        ureq::Error::Transport(t) => format!("cannot reach {url}: {t}"),
    })?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("download of {url} failed: {e}"))?;
    if bytes.len() as u64 > max {
        return Err(format!("{url} is larger than expected"));
    }
    Ok(bytes)
}

impl Ctx {
    fn state(&self) -> PathBuf {
        self.root.join("var/lib/afr")
    }

    fn installed_dir(&self) -> PathBuf {
        self.state().join("installed")
    }

    fn installed(&self) -> Result<BTreeMap<String, Manifest>> {
        let mut all = BTreeMap::new();
        let dir = self.installed_dir();
        if !dir.exists() {
            return Ok(all);
        }
        for entry in fs::read_dir(&dir).map_err(err)? {
            let path = entry.map_err(err)?.path();
            let Some(name) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".json"))
            else {
                continue;
            };
            let manifest: Manifest = serde_json::from_slice(&fs::read(&path).map_err(err)?)
                .map_err(|e| format!("damaged record for {name}: {e}"))?;
            all.insert(name.to_owned(), manifest);
        }
        Ok(all)
    }

    fn versions(installed: &BTreeMap<String, Manifest>) -> BTreeMap<String, String> {
        installed
            .iter()
            .map(|(n, m)| (n.clone(), m.version.clone()))
            .collect()
    }

    /// The cached index, re-verified on every use.
    fn index(&self) -> Result<Index> {
        let state = self.state();
        let (Ok(bytes), Ok(sig)) = (
            fs::read(state.join("index.json")),
            fs::read(state.join("index.json.sig")),
        ) else {
            return Err("no package list yet; run `afr update`".into());
        };
        format::verify_index(&bytes, &sig, &self.keys, self.now).map_err(|e| match e {
            format::Error::Expired => "the package list has expired; run `afr update`".to_owned(),
            other => other.to_string(),
        })
    }

    fn confirm(&self, question: &str) -> Result<bool> {
        if self.assume_yes {
            return Ok(true);
        }
        print!("{question} [y/N] ");
        io::stdout().flush().map_err(err)?;
        let mut answer = String::new();
        io::stdin().lock().read_line(&mut answer).map_err(err)?;
        Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
    }
}

/// Serializes concurrent `afr` runs (two terminals at once).
struct Lock(PathBuf);
impl Lock {
    fn take(ctx: &Ctx) -> Result<Self> {
        let path = ctx.state().join("lock");
        fs::create_dir_all(ctx.state()).map_err(err)?;
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => Ok(Self(path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(format!(
                "another afr is running (if not, delete {})",
                path.display()
            )),
            Err(e) => Err(err(e)),
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(err)?;
    fs::rename(&tmp, path).map_err(err)
}

fn human(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

// --------------------------------------------------------------- update

fn update(ctx: &Ctx) -> Result<()> {
    let _lock = Lock::take(ctx)?;
    let index = (ctx.fetch)(
        &format!("{}index.json", ctx.repo),
        format::MAX_INDEX_BYTES as u64,
    )?;
    let sig = (ctx.fetch)(
        &format!("{}index.json.sig", ctx.repo),
        format::MAX_SIG_BYTES as u64,
    )?;
    let parsed = format::verify_index(&index, &sig, &ctx.keys, ctx.now).map_err(err)?;
    // Never accept an older list than the one already trusted (rollback).
    if let Ok(current) = ctx.index() {
        if parsed.generated < current.generated {
            return Err("the server returned an older package list than the one on this device; try again later".into());
        }
    }
    write_atomic(&ctx.state().join("index.json"), &index)?;
    write_atomic(&ctx.state().join("index.json.sig"), &sig)?;
    let installed = ctx.installed()?;
    let upgrades = format::install_plan(
        &parsed,
        &installed
            .keys()
            .map(String::as_str)
            .filter(|n| parsed.packages.contains_key(*n))
            .collect::<Vec<_>>(),
        &Ctx::versions(&installed),
    )
    .map_err(err)?;
    println!("{} packages available.", parsed.packages.len());
    if !upgrades.is_empty() {
        println!("{} can be upgraded; run `afr upgrade`.", upgrades.len());
    }
    Ok(())
}

// -------------------------------------------------------------- install

struct Staged {
    files: Vec<String>,
    dirs: BTreeSet<String>,
}

/// Unpacks a verified archive into `staging`, re-checking every entry.
fn unpack(bytes: &[u8], staging: &Path) -> Result<Staged> {
    if staging.exists() {
        fs::remove_dir_all(staging).map_err(err)?;
    }
    fs::create_dir_all(staging).map_err(err)?;
    let decoder = zstd::stream::read::Decoder::new(bytes).map_err(err)?;
    let mut archive = tar::Archive::new(decoder);
    let mut staged = Staged {
        files: Vec::new(),
        dirs: BTreeSet::new(),
    };
    for entry in archive.entries().map_err(err)? {
        let mut entry = entry.map_err(err)?;
        let raw = String::from_utf8(entry.path_bytes().into_owned())
            .map_err(|_| "non-UTF-8 path in package".to_owned())?;
        let rel = format::archive_entry_path(&raw).map_err(err)?;
        let dest = staging.join(&rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(err)?;
        }
        use tar::EntryType::*;
        match entry.header().entry_type() {
            Directory => {
                fs::create_dir_all(&dest).map_err(err)?;
                staged.dirs.insert(rel);
                continue;
            }
            Regular | Continuous => {
                let mut file = fs::File::create(&dest).map_err(err)?;
                io::copy(&mut entry, &mut file).map_err(err)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = entry.header().mode().map_err(err)? & 0o755;
                    fs::set_permissions(&dest, fs::Permissions::from_mode(mode)).map_err(err)?;
                }
            }
            Symlink => {
                let target = entry.link_name_bytes().ok_or("symlink without target")?;
                let target = std::str::from_utf8(&target)
                    .map_err(|_| "non-UTF-8 link")?
                    .to_owned();
                format::check_symlink(&rel, &target).map_err(err)?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(&target, &dest).map_err(err)?;
                #[cfg(not(unix))]
                return Err(format!("symlinks are only supported on Android ({rel})"));
            }
            Link => {
                let target = entry.link_name_bytes().ok_or("hard link without target")?;
                let target = format::archive_entry_path(
                    std::str::from_utf8(&target).map_err(|_| "non-UTF-8 link")?,
                )
                .map_err(err)?;
                fs::copy(staging.join(&target), &dest).map_err(|e| format!("{rel}: {e}"))?;
            }
            other => return Err(format!("{rel}: unsupported entry type {other:?}")),
        }
        staged.files.push(rel);
    }
    Ok(staged)
}

fn install_one(
    ctx: &Ctx,
    index: &Index,
    name: &str,
    installed: &mut BTreeMap<String, Manifest>,
) -> Result<()> {
    let package = &index.packages[name];
    print!("  {name} {} ... ", package.version);
    io::stdout().flush().ok();
    let bytes = (ctx.fetch)(
        &format!("{}{}", ctx.repo, package.path),
        package.size.min(MAX_PACKAGE_BYTES),
    )?;
    if bytes.len() as u64 != package.size || format::sha256_hex(&bytes) != package.sha256 {
        return Err(format!("{name}: download does not match the signed package list (corrupted or tampered); nothing was installed"));
    }
    let staging = ctx.state().join("staging").join(name);
    let staged = unpack(&bytes, &staging)?;

    // Refuse to overwrite files that belong to another package.
    let owners: BTreeMap<&str, &str> = installed
        .iter()
        .filter(|(other, _)| other.as_str() != name)
        .flat_map(|(other, m)| m.files.iter().map(move |f| (f.as_str(), other.as_str())))
        .collect();
    let previous: BTreeSet<String> = installed
        .get(name)
        .map(|m| m.files.iter().cloned().collect())
        .unwrap_or_default();
    for file in &staged.files {
        if let Some(owner) = owners.get(file.as_str()) {
            fs::remove_dir_all(&staging).ok();
            return Err(format!("{name}: {file} already belongs to package {owner}"));
        }
        let dest = ctx.root.join(file);
        if !previous.contains(file) && fs::symlink_metadata(&dest).is_ok_and(|m| m.is_dir()) {
            fs::remove_dir_all(&staging).ok();
            return Err(format!("{name}: {file} is a directory on this device"));
        }
    }

    // Record first, so an interrupted install can still be removed cleanly.
    let manifest = Manifest {
        version: package.version.clone(),
        depends: package.depends.clone(),
        files: staged.files.clone(),
    };
    let mut record = previous.iter().cloned().collect::<BTreeSet<_>>();
    record.extend(staged.files.iter().cloned());
    let interim = Manifest {
        files: record.into_iter().collect(),
        ..manifest.clone()
    };
    fs::create_dir_all(ctx.installed_dir()).map_err(err)?;
    let record_path = ctx.installed_dir().join(format!("{name}.json"));
    write_atomic(
        &record_path,
        &serde_json::to_vec_pretty(&interim).map_err(err)?,
    )?;

    for dir in &staged.dirs {
        fs::create_dir_all(ctx.root.join(dir)).map_err(err)?;
    }
    for file in &staged.files {
        let dest = ctx.root.join(file);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(err)?;
        }
        if fs::symlink_metadata(&dest).is_ok() {
            fs::remove_file(&dest).map_err(|e| format!("{file}: {e}"))?;
        }
        fs::rename(staging.join(file), &dest).map_err(|e| format!("{file}: {e}"))?;
    }
    for old in previous.iter().filter(|f| !staged.files.contains(f)) {
        let _ = fs::remove_file(ctx.root.join(old));
        prune_dirs(&ctx.root, old);
    }
    write_atomic(
        &record_path,
        &serde_json::to_vec_pretty(&manifest).map_err(err)?,
    )?;
    fs::remove_dir_all(&staging).ok();
    // Leave no empty staging directory behind (fails harmlessly if busy).
    let _ = fs::remove_dir(ctx.state().join("staging"));
    installed.insert(name.to_owned(), manifest);
    println!("done");
    Ok(())
}

fn install(ctx: &Ctx, names: &[String], upgrade_all: bool) -> Result<()> {
    let _lock = Lock::take(ctx)?;
    let index = ctx.index()?;
    let mut installed = ctx.installed()?;
    let requested: Vec<&str> = if upgrade_all {
        installed
            .keys()
            .map(String::as_str)
            .filter(|n| index.packages.contains_key(*n))
            .collect()
    } else {
        names.iter().map(String::as_str).collect()
    };
    if requested.is_empty() {
        return Err("name at least one package, e.g. `afr install jq`".into());
    }
    let plan = format::install_plan(&index, &requested, &Ctx::versions(&installed)).map_err(
        |e| match e {
            format::Error::MissingPackage(name) => {
                format!("unknown package: {name} (try `afr search`)")
            }
            other => other.to_string(),
        },
    )?;
    if plan.is_empty() {
        println!("Everything is up to date.");
        return Ok(());
    }
    let (mut download, mut size) = (0, 0);
    let mut summary = String::new();
    for name in &plan {
        let p = &index.packages[name];
        download += p.size;
        size += p.installed_size;
        let action = match installed.get(name) {
            Some(m) => format!("upgrade {} -> {}", m.version, p.version),
            None => format!("install {}", p.version),
        };
        let _ = writeln!(summary, "  {name:<20} {action}");
    }
    print!("{summary}");
    println!(
        "Download {}, uses {} on this device.",
        human(download),
        human(size)
    );
    if !ctx.confirm("Continue?")? {
        println!("Cancelled.");
        return Ok(());
    }
    for name in &plan {
        install_one(ctx, &index, name, &mut installed)?;
    }
    Ok(())
}

// --------------------------------------------------------------- remove

/// Removes now-empty parent directories of `file`, never the prefix itself.
fn prune_dirs(root: &Path, file: &str) {
    let mut path = root.join(file);
    while path.pop() && path != root && path.starts_with(root) {
        if fs::remove_dir(&path).is_err() {
            break;
        }
    }
}

fn remove(ctx: &Ctx, names: &[String]) -> Result<()> {
    let _lock = Lock::take(ctx)?;
    let installed = ctx.installed()?;
    if names.is_empty() {
        return Err("name at least one package, e.g. `afr remove jq`".into());
    }
    for name in names {
        if !installed.contains_key(name) {
            return Err(format!("{name} is not installed"));
        }
        let users: Vec<&str> = installed
            .iter()
            .filter(|(other, m)| !names.contains(other) && m.depends.contains(name))
            .map(|(other, _)| other.as_str())
            .collect();
        if !users.is_empty() {
            return Err(format!(
                "{name} is needed by: {} (remove those first)",
                users.join(", ")
            ));
        }
    }
    println!("Remove: {}", names.join(", "));
    if !ctx.confirm("Continue?")? {
        println!("Cancelled.");
        return Ok(());
    }
    for name in names {
        for file in &installed[name].files {
            // Paths come from our own record but are re-checked anyway.
            if format::archive_entry_path(file).is_err() {
                continue;
            }
            let _ = fs::remove_file(ctx.root.join(file));
            prune_dirs(&ctx.root, file);
        }
        fs::remove_file(ctx.installed_dir().join(format!("{name}.json"))).map_err(err)?;
        println!("  removed {name}");
    }
    // Only succeeds when no package is left: no empty record directory.
    let _ = fs::remove_dir(ctx.installed_dir());
    Ok(())
}

// ------------------------------------------------------------ queries

fn list(ctx: &Ctx, all: bool) -> Result<()> {
    let installed = ctx.installed()?;
    let index = ctx.index();
    if all {
        let index = index?;
        for (name, p) in &index.packages {
            let mark = if installed.contains_key(name) {
                " [installed]"
            } else {
                ""
            };
            println!("{name} {}{mark}\n    {}", p.version, p.description);
        }
        return Ok(());
    }
    if installed.is_empty() {
        println!("No packages installed. Try `afr update` then `afr search`.");
    }
    for (name, m) in &installed {
        let newer = index
            .as_ref()
            .ok()
            .and_then(|i| i.packages.get(name))
            .filter(|p| format::compare_versions(&p.version, &m.version).is_gt())
            .map(|p| format!(" (upgrade to {})", p.version))
            .unwrap_or_default();
        println!("{name} {}{newer}", m.version);
    }
    Ok(())
}

fn search(ctx: &Ctx, term: &str) -> Result<()> {
    let index = ctx.index()?;
    let installed = ctx.installed()?;
    let term = term.to_lowercase();
    let mut found = 0;
    for (name, p) in &index.packages {
        if name.contains(&term) || p.description.to_lowercase().contains(&term) {
            found += 1;
            let mark = if installed.contains_key(name) {
                " [installed]"
            } else {
                ""
            };
            println!("{name} {}{mark}\n    {}", p.version, p.description);
        }
    }
    if found == 0 {
        println!("No packages match \"{term}\".");
    }
    Ok(())
}

fn show(ctx: &Ctx, name: &str) -> Result<()> {
    let index = ctx.index()?;
    let p = index
        .packages
        .get(name)
        .ok_or_else(|| format!("unknown package: {name}"))?;
    println!("Package:     {name}\nVersion:     {}\nDepends:     {}\nLicense:     {}\nDownload:    {}\nInstalled:   {}\nDescription: {}",
        p.version,
        if p.depends.is_empty() { "-".to_owned() } else { p.depends.join(", ") },
        p.license, human(p.size), human(p.installed_size), p.description);
    if let Some(m) = ctx.installed()?.get(name) {
        println!("Status:      installed ({})", m.version);
    }
    Ok(())
}

const HELP: &str = "\
afr — packages for the PocketXterm local terminal

  afr update              download the latest package list
  afr search <word>       find packages
  afr show <package>      details of a package
  afr install <pkg>...    install packages (and what they need)
  afr upgrade             upgrade installed packages
  afr remove <pkg>...     remove packages
  afr list [--all]        installed packages (or everything available)

Options: -y  answer yes to questions
Packages are signed; afr refuses anything the maintainer did not sign.
There is no root on this terminal, so sudo is not needed (or available).";

fn run(ctx: &Ctx, args: &[String]) -> Result<()> {
    let (command, rest) = args.split_first().ok_or_else(|| HELP.to_owned())?;
    match command.as_str() {
        "update" => update(ctx),
        "install" | "add" => install(ctx, rest, false),
        "upgrade" => install(ctx, &[], true),
        "remove" | "uninstall" => remove(ctx, rest),
        "list" => list(ctx, rest.iter().any(|a| a == "--all" || a == "-a")),
        "search" => search(ctx, rest.first().map(String::as_str).unwrap_or("")),
        "show" | "info" => show(
            ctx,
            rest.first().ok_or("which package? e.g. `afr show jq`")?,
        ),
        "help" | "-h" | "--help" => {
            println!("{HELP}");
            Ok(())
        }
        "version" | "--version" => {
            println!("afr {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        other => Err(format!("unknown command `{other}`\n\n{HELP}")),
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let assume_yes = args.iter().any(|a| a == "-y" || a == "--yes");
    args.retain(|a| a != "-y" && a != "--yes");
    let result = repo_url().and_then(|repo| {
        let ctx = Ctx {
            root: PathBuf::from(format::PREFIX),
            repo,
            keys: trusted_keys(),
            fetch: Box::new(http_fetch),
            assume_yes,
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };
        run(&ctx, &args)
    });
    if let Err(message) = result {
        eprintln!("afr: {message}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests;
