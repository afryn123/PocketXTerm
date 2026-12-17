use super::*;

const NOW: u64 = 1_800_000_000;

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn package(name: &str, version: &str, depends: &[&str]) -> Package {
    Package {
        version: version.into(),
        depends: depends.iter().map(|d| d.to_string()).collect(),
        path: archive_path(name, version),
        sha256: "ab".repeat(32),
        size: 10,
        installed_size: 20,
        license: "MIT".into(),
        description: "test".into(),
    }
}

fn index() -> Index {
    let mut index = Index::new("stable");
    index.generated = NOW - 60;
    index.valid_until = NOW + 86_400;
    for (name, deps) in [
        ("jq", &["oniguruma"][..]),
        ("oniguruma", &[][..]),
        ("git", &["zlib", "openssl"][..]),
        ("zlib", &[][..]),
        ("openssl", &["zlib"][..]),
    ] {
        index
            .packages
            .insert(name.into(), package(name, "1.0-1", deps));
    }
    index
}

#[test]
fn signed_index_round_trips() {
    let (bytes, sig) = sign_index(&index(), &key(1)).unwrap();
    let parsed = verify_index(&bytes, &sig, &[key(1).verifying_key()], NOW).unwrap();
    assert_eq!(parsed, index());
}

#[test]
fn rejects_tampering_wrong_key_and_freshness() {
    let (bytes, sig) = sign_index(&index(), &key(1)).unwrap();
    let trusted = [key(1).verifying_key()];

    let mut tampered = bytes.clone();
    let at = tampered.iter().position(|&b| b == b'M').unwrap(); // "MIT"
    tampered[at] = b'N';
    assert_eq!(
        verify_index(&tampered, &sig, &trusted, NOW),
        Err(Error::BadSignature)
    );

    let other = [key(2).verifying_key()];
    assert!(matches!(
        verify_index(&bytes, &sig, &other, NOW),
        Err(Error::UnknownKey(_))
    ));

    assert_eq!(
        verify_index(&bytes, &sig, &trusted, NOW + 86_400),
        Err(Error::Expired)
    );
    assert_eq!(
        verify_index(&bytes, &sig, &trusted, NOW - 60 - CLOCK_SKEW_SECS - 1),
        Err(Error::FromFuture)
    );
    assert_eq!(
        verify_index(&bytes, b"not json", &trusted, NOW),
        Err(Error::BadSignature)
    );
}

#[test]
fn rejects_structural_problems_before_signing() {
    let mut bad = index();
    bad.packages.get_mut("jq").unwrap().path = "../../etc/passwd".into();
    assert!(sign_index(&bad, &key(1)).is_err());

    let mut bad = index();
    bad.packages
        .get_mut("jq")
        .unwrap()
        .depends
        .push("missing".into());
    assert!(matches!(
        sign_index(&bad, &key(1)),
        Err(Error::MissingPackage(_))
    ));

    let mut bad = index();
    bad.packages.get_mut("jq").unwrap().sha256 = "AB".repeat(32);
    assert!(sign_index(&bad, &key(1)).is_err());

    let mut bad = index();
    bad.arch = "x86_64".into();
    assert!(sign_index(&bad, &key(1)).is_err());

    for name in ["", "Jq", "-jq", "jq/x", "j q", &"a".repeat(65)] {
        assert!(check_name(name).is_err(), "{name}");
    }
    for version in ["", "v1", "1:2.0", "1.0/2", "1 0"] {
        assert!(check_version(version).is_err(), "{version}");
    }
}

#[test]
fn keys_round_trip_as_text() {
    let secret = key(7);
    let restored = secret_key_from_text(&secret_key_to_text(&secret)).unwrap();
    assert_eq!(restored.to_bytes(), secret.to_bytes());
    let public = public_key_from_text(&public_key_to_text(&secret.verifying_key())).unwrap();
    assert_eq!(public, secret.verifying_key());
    assert!(public_key_from_text("ssh-ed25519 AAAA").is_err());
    assert!(secret_key_from_text(&public_key_to_text(&public)).is_err());
}

#[test]
fn versions_compare_like_dpkg() {
    use Ordering::*;
    for (a, b, expected) in [
        ("1.0", "1.0", Equal),
        ("1.0", "1.1", Less),
        ("1.10", "1.9", Greater),
        ("1.0~rc1", "1.0", Less),
        ("1.0", "1.0-1", Less),
        ("1.0-2", "1.0-10", Less),
        ("2.47.1-1", "2.47.0-9", Greater),
        ("1.0a", "1.0", Greater),
        ("1.0+git1", "1.0", Greater),
        ("007", "7", Equal),
    ] {
        assert_eq!(compare_versions(a, b), expected, "{a} vs {b}");
        assert_eq!(compare_versions(b, a), expected.reverse(), "{b} vs {a}");
    }
}

#[test]
fn plans_dependencies_first_and_skips_current() {
    let index = index();
    let none = BTreeMap::new();
    assert_eq!(
        install_plan(&index, &["git"], &none).unwrap(),
        ["zlib", "openssl", "git"]
    );
    assert_eq!(
        install_plan(&index, &["jq", "git"], &none).unwrap(),
        ["oniguruma", "jq", "zlib", "openssl", "git"]
    );

    let mut installed = BTreeMap::new();
    installed.insert("zlib".to_string(), "1.0-1".to_string());
    installed.insert("openssl".to_string(), "0.9-1".to_string());
    assert_eq!(
        install_plan(&index, &["git"], &installed).unwrap(),
        ["openssl", "git"]
    );

    assert!(matches!(
        install_plan(&index, &["nope"], &none),
        Err(Error::MissingPackage(_))
    ));

    let mut cyclic = index.clone();
    cyclic
        .packages
        .get_mut("zlib")
        .unwrap()
        .depends
        .push("git".into());
    assert!(matches!(
        install_plan(&cyclic, &["git"], &none),
        Err(Error::DependencyCycle(_))
    ));
}

#[test]
fn archive_paths_stay_inside_the_prefix() {
    assert_eq!(archive_entry_path("./bin/jq").unwrap(), "bin/jq");
    assert_eq!(archive_entry_path("share//man/").unwrap(), "share/man");
    for raw in ["/etc/passwd", "../x", "bin/../../x", "a\\b", "", "./"] {
        assert!(archive_entry_path(raw).is_err(), "{raw}");
    }

    assert!(check_symlink("bin/vi", "nano").is_ok());
    assert!(check_symlink("lib/libz.so", "libz.so.1.3").is_ok());
    assert!(check_symlink("share/x/y", "../../bin/jq").is_ok());
    assert!(check_symlink("bin/sh", &format!("{PREFIX}/bin/dash")).is_ok());
    for (entry, target) in [
        ("bin/x", "../../etc/passwd"),
        ("bin/x", "/system/bin/sh"),
        ("bin/x", &format!("{PREFIX}/../../shared_prefs")),
        ("bin/x", &format!("{PREFIX}evil/bin")),
        ("x", ".."),
    ] {
        assert!(check_symlink(entry, target).is_err(), "{entry} -> {target}");
    }
}

#[test]
fn committed_stable_key_is_valid() {
    let key = public_key_from_text(include_str!("../../keys/stable.pub")).unwrap();
    assert_eq!(key_id(&key), "465996d5337bce3a");
}
