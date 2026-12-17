use super::*;
use afr_format::Package;
use ed25519_dalek::SigningKey;
use std::cell::RefCell;
use std::rc::Rc;

const NOW: u64 = 1_800_000_000;
const REPO: &str = "https://repo.test/stable/";

fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        builder.append_data(&mut header, path, *data).unwrap();
    }
    zstd::encode_all(&builder.into_inner().unwrap()[..], 3).unwrap()
}

/// An in-memory repository served through `Ctx::fetch`.
#[derive(Clone, Default)]
struct Server(Rc<RefCell<BTreeMap<String, Vec<u8>>>>);

impl Server {
    fn publish(&self, generated: u64, packages: &[(&str, &str, &[&str], Vec<u8>)]) {
        self.publish_valid(generated, 30, packages)
    }

    fn publish_valid(
        &self,
        generated: u64,
        days: u64,
        packages: &[(&str, &str, &[&str], Vec<u8>)],
    ) {
        let mut index = Index::new("stable");
        index.generated = generated;
        index.valid_until = generated + days * 86_400;
        let mut files = self.0.borrow_mut();
        for (name, version, depends, bytes) in packages {
            let path = format::archive_path(name, version);
            index.packages.insert(
                name.to_string(),
                Package {
                    version: version.to_string(),
                    depends: depends.iter().map(|d| d.to_string()).collect(),
                    path: path.clone(),
                    sha256: format::sha256_hex(bytes),
                    size: bytes.len() as u64,
                    installed_size: 1,
                    license: "MIT".into(),
                    description: format!("{name} test package"),
                },
            );
            files.insert(format!("{REPO}{path}"), bytes.clone());
        }
        let (bytes, sig) = format::sign_index(&index, &SigningKey::from_bytes(&[9; 32])).unwrap();
        files.insert(format!("{REPO}index.json"), bytes);
        files.insert(format!("{REPO}index.json.sig"), sig);
    }
}

fn ctx(root: &Path, server: &Server, now: u64) -> Ctx {
    let files = server.0.clone();
    Ctx {
        root: root.to_owned(),
        repo: REPO.into(),
        keys: vec![SigningKey::from_bytes(&[9; 32]).verifying_key()],
        fetch: Box::new(move |url, max, out| {
            let files = files.borrow();
            let bytes = files.get(url).ok_or_else(|| format!("not found: {url}"))?;
            if bytes.len() as u64 > max {
                return Err("too large".into());
            }
            out.write_all(bytes).map_err(|e| e.to_string())?;
            Ok(bytes.len() as u64)
        }),
        assume_yes: true,
        now,
    }
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[test]
fn installs_with_dependencies_upgrades_and_removes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let server = Server::default();
    server.publish(
        NOW - 100,
        &[
            (
                "jq",
                "1.7-1",
                &["onig"],
                archive(&[("bin/jq", b"jq-1"), ("share/doc/jq/README", b"doc")]),
            ),
            (
                "onig",
                "6.9-1",
                &[],
                archive(&[("lib/libonig.so", b"onig")]),
            ),
        ],
    );
    let c = ctx(root, &server, NOW);
    assert!(install(&c, &names(&["jq"]), false)
        .unwrap_err()
        .contains("afr update"));
    update(&c).unwrap();
    install(&c, &names(&["jq"]), false).unwrap();
    assert_eq!(fs::read(root.join("bin/jq")).unwrap(), b"jq-1");
    assert_eq!(fs::read(root.join("lib/libonig.so")).unwrap(), b"onig");
    let installed = c.installed().unwrap();
    assert_eq!(installed["jq"].version, "1.7-1");
    assert_eq!(installed["jq"].depends, ["onig"]);

    // New revision drops the README and changes the binary.
    server.publish(
        NOW,
        &[
            ("jq", "1.7-2", &["onig"], archive(&[("bin/jq", b"jq-2")])),
            (
                "onig",
                "6.9-1",
                &[],
                archive(&[("lib/libonig.so", b"onig")]),
            ),
        ],
    );
    update(&c).unwrap();
    install(&c, &[], true).unwrap();
    assert_eq!(fs::read(root.join("bin/jq")).unwrap(), b"jq-2");
    assert!(
        !root.join("share").exists(),
        "obsolete files and empty dirs are pruned"
    );
    install(&c, &names(&["jq"]), false).unwrap(); // already current: no-op

    // onig is still needed by jq.
    assert!(remove(&c, &names(&["onig"]))
        .unwrap_err()
        .contains("needed by: jq"));
    remove(&c, &names(&["jq", "onig"])).unwrap();
    assert!(!root.join("bin").exists() && !root.join("lib").exists());
    assert!(c.installed().unwrap().is_empty());
    // Only the signed package list remains: no empty record/staging dirs.
    let mut left: Vec<String> = fs::read_dir(root.join("var/lib/afr"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["index.json", "index.json.sig"]);
    assert!(root.exists(), "the prefix itself is never removed");
}

#[test]
fn refuses_tampered_downloads_and_file_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let server = Server::default();
    server.publish(
        NOW,
        &[
            ("a", "1-1", &[], archive(&[("bin/tool", b"a")])),
            ("b", "1-1", &[], archive(&[("bin/tool", b"b")])),
        ],
    );
    let c = ctx(root, &server, NOW);
    update(&c).unwrap();

    let path = format!("{REPO}{}", format::archive_path("a", "1-1"));
    let good = server.0.borrow()[&path].clone();
    server
        .0
        .borrow_mut()
        .insert(path.clone(), archive(&[("bin/tool", b"evil")]));
    // Rejected either by size (download cap) or by hash: never installed.
    let error = install(&c, &names(&["a"]), false).unwrap_err();
    assert!(
        error.contains("does not match") || error.contains("too large"),
        "{error}"
    );
    assert!(!root.join("bin/tool").exists());
    // Same size, different content: caught by the hash.
    let mut same_size = good.clone();
    same_size[0] ^= 0xff;
    server.0.borrow_mut().insert(path.clone(), same_size);
    assert!(install(&c, &names(&["a"]), false)
        .unwrap_err()
        .contains("does not match"));
    assert!(!root.join("bin/tool").exists());
    server.0.borrow_mut().insert(path, good);

    install(&c, &names(&["a"]), false).unwrap();
    assert!(install(&c, &names(&["b"]), false)
        .unwrap_err()
        .contains("already belongs to package a"));
    assert_eq!(fs::read(root.join("bin/tool")).unwrap(), b"a");
}

#[test]
fn rejects_rollback_expiry_and_foreign_signatures() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::default();
    server.publish(NOW, &[("a", "1-1", &[], archive(&[("bin/a", b"a")]))]);
    let c = ctx(dir.path(), &server, NOW);
    update(&c).unwrap();

    server.publish(
        NOW - 1000,
        &[("a", "0-1", &[], archive(&[("bin/a", b"old")]))],
    );
    assert!(update(&c).unwrap_err().contains("older package list"));

    let later = ctx(dir.path(), &server, NOW + 31 * 86_400);
    assert!(later.index().unwrap_err().contains("expired"));
    // The stored list has expired, but an older one that is still valid is
    // a rollback all the same.
    server.publish_valid(
        NOW - 1000,
        365,
        &[("a", "0-1", &[], archive(&[("bin/a", b"old")]))],
    );
    assert!(update(&later).unwrap_err().contains("older package list"));

    let mut stranger = ctx(dir.path(), &server, NOW);
    stranger.keys = vec![SigningKey::from_bytes(&[1; 32]).verifying_key()];
    assert!(stranger.index().unwrap_err().contains("untrusted key"));
}

#[test]
fn lock_is_exclusive_released_and_leaves_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &Server::default(), NOW);
    let held = Lock::take(&c).unwrap();
    assert!(Lock::take(&c).err().unwrap().contains("another afr"));
    drop(held);
    assert!(!c.state().join("lock").exists());
    // A file left by a killed afr is not locked: it is reused, not an error.
    fs::write(c.state().join("lock"), b"").unwrap();
    drop(Lock::take(&c).unwrap());
}

#[test]
fn only_https_or_loopback_repositories() {
    for (value, ok) in [
        ("https://pkgs.example/stable", true),
        ("http://127.0.0.1:8080/stable/", true),
        ("http://localhost:9000/", true),
        ("http://example.com/stable/", false),
        ("http://127.0.0.1.evil.com/", false),
        ("file:///sdcard/repo/", false),
    ] {
        std::env::set_var("AFR_REPO", value);
        assert_eq!(repo_url().is_ok(), ok, "{value}");
    }
    std::env::remove_var("AFR_REPO");
}
