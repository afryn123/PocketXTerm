#![cfg(windows)]
use super::*;

fn fixture() -> (tempfile::TempDir, SavedStore) {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-vaults");
    std::fs::create_dir_all(&parent).unwrap();
    let directory = tempfile::tempdir_in(parent.canonicalize().unwrap()).unwrap();
    let store = SavedStore::new(Protector::desktop(), Some(directory.path().to_owned()));
    (directory, store)
}

fn request(remember_credentials: bool) -> SaveConnection {
    SaveConnection {
        transport: crate::transport::TransportMode::Direct,
        name: "Production".into(),
        host: "private-host.example".into(),
        port: 2222,
        username: "deployment".into(),
        auth: AuthMethod::Password {
            password: "test-secret-not-for-production-7c985f".into(),
        },
        remember_credentials,
    }
}

fn contains(bytes: &[u8], needle: &str) -> bool {
    bytes
        .windows(needle.len())
        .any(|part| part == needle.as_bytes())
}

#[test]
fn password_and_profile_are_encrypted_and_summary_never_exposes_auth() {
    let (directory, store) = fixture();
    let saved = store.save(request(true)).unwrap();
    assert!(saved.has_credentials);
    let listed = store.list().unwrap();
    assert_eq!(listed[0].id, saved.id);
    let summary = serde_json::to_value(&listed[0]).unwrap();
    for field in [
        "auth",
        "password",
        "privateKey",
        "passphrase",
        "credentials",
    ] {
        assert!(summary.get(field).is_none());
    }
    let bytes = std::fs::read(directory.path().join("connections.sqlite3")).unwrap();
    for marker in [
        "test-secret-not-for-production-7c985f",
        "private-host.example",
        "deployment",
    ] {
        assert!(!contains(&bytes, marker));
    }
    let params = store.connect_params(&saved.id, None, 80, 24).unwrap();
    assert!(
        matches!(&params.auth, AuthMethod::Password { password } if password == "test-secret-not-for-production-7c985f")
    );
}

#[test]
fn metadata_only_saving_discards_credentials_and_requires_a_new_password() {
    let (_directory, store) = fixture();
    let saved = store.save(request(false)).unwrap();
    assert!(!saved.has_credentials);
    assert!(matches!(
        store.connect_params(&saved.id, None, 80, 24),
        Err(AppError::CredentialsRequired)
    ));
    let params = store
        .connect_params(
            &saved.id,
            Some(AuthMethod::Password {
                password: "temporary".into(),
            }),
            80,
            24,
        )
        .unwrap();
    assert!(matches!(&params.auth, AuthMethod::Password { password } if password == "temporary"));
    assert!(
        !store.list().unwrap()[0].has_credentials,
        "one-time credentials must not become persisted"
    );
}

#[test]
fn private_key_and_passphrase_are_encrypted() {
    let (directory, store) = fixture();
    let mut input = request(true);
    input.auth = AuthMethod::PrivateKey {
        private_key: "TEST-PRIVATE-KEY-6a119d".into(),
        passphrase: Some("TEST-PASSPHRASE-9842af".into()),
    };
    let saved = store.save(input).unwrap();
    let bytes = std::fs::read(directory.path().join("connections.sqlite3")).unwrap();
    assert!(!contains(&bytes, "TEST-PRIVATE-KEY-6a119d"));
    assert!(!contains(&bytes, "TEST-PASSPHRASE-9842af"));
    let params = store.connect_params(&saved.id, None, 80, 24).unwrap();
    assert!(
        matches!(&params.auth, AuthMethod::PrivateKey { private_key, passphrase } if private_key == "TEST-PRIVATE-KEY-6a119d" && passphrase.as_deref() == Some("TEST-PASSPHRASE-9842af"))
    );
}

#[test]
fn listing_never_decrypts_credentials_and_damaged_credentials_fail_closed() {
    let (_directory, store) = fixture();
    let saved = store.save(request(true)).unwrap();
    store
        .database()
        .unwrap()
        .execute(
            "UPDATE saved_connections SET credentials = ?1 WHERE id = ?2",
            params![vec![0u8; 64], saved.id],
        )
        .unwrap();
    assert_eq!(
        store.list().unwrap().len(),
        1,
        "listing must not read credential plaintext"
    );
    assert!(matches!(
        store.connect_params(&saved.id, None, 80, 24),
        Err(AppError::Storage)
    ));
}

#[test]
fn ciphertext_cannot_be_swapped_between_records_or_record_types() {
    let (_directory, store) = fixture();
    let first = store.save(request(true)).unwrap();
    let second = store.save(request(true)).unwrap();
    store.database().unwrap().execute("UPDATE saved_connections SET credentials = (SELECT credentials FROM saved_connections WHERE id = ?1) WHERE id = ?2", params![first.id, second.id]).unwrap();
    assert!(matches!(
        store.connect_params(&second.id, None, 80, 24),
        Err(AppError::Storage)
    ));
    store
        .database()
        .unwrap()
        .execute(
            "UPDATE saved_connections SET credentials = payload WHERE id = ?1",
            [&first.id],
        )
        .unwrap();
    assert!(matches!(
        store.connect_params(&first.id, None, 80, 24),
        Err(AppError::Storage)
    ));
}

#[test]
fn profile_survives_reopening_then_delete_removes_its_credentials() {
    let (directory, store) = fixture();
    let saved = store.save(request(true)).unwrap();
    let reopened = SavedStore::new(Protector::desktop(), Some(directory.path().to_owned()));
    assert_eq!(reopened.list().unwrap()[0].id, saved.id);
    reopened.mark_used(&saved.id).unwrap();
    assert!(reopened.list().unwrap()[0].last_used_at.is_some());
    reopened.delete(&saved.id).unwrap();
    assert!(store.list().unwrap().is_empty());
    assert!(matches!(
        store.connect_params(&saved.id, None, 80, 24),
        Err(AppError::SavedConnectionNotFound)
    ));
}

#[test]
fn trusted_keys_persist_and_cannot_be_replaced_or_reused_on_another_port() {
    let (directory, store) = fixture();
    let first = HostKeyInfo {
        algorithm: "ssh-ed25519".into(),
        fingerprint: "SHA256:first".into(),
    };
    let second = HostKeyInfo {
        fingerprint: "SHA256:changed".into(),
        ..first.clone()
    };
    store.trust_host("[2001:DB8::1]", 22, &first).unwrap();
    let reopened = SavedStore::new(Protector::desktop(), Some(directory.path().to_owned()));
    assert_eq!(
        reopened.host_key("2001:db8::1", 22).unwrap(),
        Some(first.clone())
    );
    assert!(reopened.host_key("2001:db8::1", 2222).unwrap().is_none());
    assert!(matches!(
        reopened.trust_host("2001:db8::1", 22, &second),
        Err(AppError::HostKeyRejected(_))
    ));
    assert_eq!(reopened.host_key("2001:db8::1", 22).unwrap(), Some(first));
}

#[test]
fn query_parameters_cannot_delete_other_profiles() {
    let (_directory, store) = fixture();
    store.save(request(true)).unwrap();
    assert!(matches!(
        store.delete("' OR 1=1 --"),
        Err(AppError::SavedConnectionNotFound)
    ));
    assert_eq!(store.list().unwrap().len(), 1);
}

fn edit(id: &str, credentials: CredentialChange) -> UpdateConnection {
    UpdateConnection {
        transport: crate::transport::TransportMode::Direct,
        id: id.into(),
        name: "Production".into(),
        host: "private-host.example".into(),
        port: 2222,
        username: "deployment".into(),
        auth_type: "password".into(),
        credentials,
    }
}

fn stored_password(store: &SavedStore, id: &str) -> Option<String> {
    let params = store.connect_params(id, None, 80, 24).ok()?;
    match &params.auth {
        AuthMethod::Password { password } => Some(password.clone()),
        AuthMethod::PrivateKey { .. } => None,
    }
}

#[test]
fn edit_renames_and_keeps_credentials_for_the_same_server() {
    let (_directory, store) = fixture();
    let saved = store.save(request(true)).unwrap();
    let mut change = edit(&saved.id, CredentialChange::Keep);
    change.name = "Renamed".into();
    // Host comparison is case-insensitive, like trusted host keys.
    change.host = "PRIVATE-HOST.example".into();
    let updated = store.update(change).unwrap();
    assert_eq!(updated.name, "Renamed");
    assert!(updated.has_credentials);
    assert_eq!(updated.created_at, saved.created_at);
    assert_eq!(
        stored_password(&store, &saved.id).as_deref(),
        Some("test-secret-not-for-production-7c985f")
    );
    assert_eq!(store.list().unwrap().len(), 1);
}

#[test]
fn edit_cannot_redirect_remembered_credentials_to_another_target() {
    let (_directory, store) = fixture();
    let saved = store.save(request(true)).unwrap();
    for change in [
        UpdateConnection {
            transport: crate::transport::TransportMode::Direct,
            host: "attacker.example".into(),
            ..edit(&saved.id, CredentialChange::Keep)
        },
        UpdateConnection {
            transport: crate::transport::TransportMode::Direct,
            port: 22,
            ..edit(&saved.id, CredentialChange::Keep)
        },
        UpdateConnection {
            transport: crate::transport::TransportMode::Direct,
            username: "root".into(),
            ..edit(&saved.id, CredentialChange::Keep)
        },
    ] {
        assert!(matches!(
            store.update(change),
            Err(AppError::InvalidInput(_))
        ));
    }
    // Nothing changed after the rejected edits.
    let listed = &store.list().unwrap()[0];
    assert_eq!(listed.host, "private-host.example");
    assert_eq!(listed.port, 2222);
    assert_eq!(listed.username, "deployment");
}

#[test]
fn edit_with_new_credentials_may_change_target_and_auth_type() {
    let (_directory, store) = fixture();
    let saved = store.save(request(true)).unwrap();
    let change = UpdateConnection {
        host: "new-host.example".into(),
        auth_type: "privateKey".into(),
        ..edit(
            &saved.id,
            CredentialChange::Replace {
                auth: AuthMethod::PrivateKey {
                    private_key: "-----BEGIN OPENSSH PRIVATE KEY-----\nfixture\n".into(),
                    passphrase: Some("fixture-passphrase".into()),
                },
            },
        )
    };
    let updated = store.update(change).unwrap();
    assert_eq!(updated.host, "new-host.example");
    assert_eq!(updated.auth_type, "privateKey");
    assert!(matches!(
        store.connect_params(&saved.id, None, 80, 24).unwrap().auth,
        AuthMethod::PrivateKey { .. }
    ));
}

#[test]
fn edit_rejects_mismatched_auth_and_keep_across_auth_types() {
    let (_directory, store) = fixture();
    let saved = store.save(request(true)).unwrap();
    // Password credentials for a profile declared as private key.
    let mismatched = UpdateConnection {
        auth_type: "privateKey".into(),
        ..edit(
            &saved.id,
            CredentialChange::Replace {
                auth: AuthMethod::Password {
                    password: "new".into(),
                },
            },
        )
    };
    assert!(matches!(
        store.update(mismatched),
        Err(AppError::InvalidInput(_))
    ));
    let keep_other_type = UpdateConnection {
        auth_type: "privateKey".into(),
        ..edit(&saved.id, CredentialChange::Keep)
    };
    assert!(matches!(
        store.update(keep_other_type),
        Err(AppError::InvalidInput(_))
    ));
    let unknown_type = UpdateConnection {
        auth_type: "agent".into(),
        ..edit(&saved.id, CredentialChange::Forget)
    };
    assert!(matches!(
        store.update(unknown_type),
        Err(AppError::InvalidInput(_))
    ));
}

#[test]
fn edit_can_forget_or_replace_credentials() {
    let (_directory, store) = fixture();
    let saved = store.save(request(true)).unwrap();
    let forgotten = store
        .update(edit(&saved.id, CredentialChange::Forget))
        .unwrap();
    assert!(!forgotten.has_credentials);
    assert!(matches!(
        store.connect_params(&saved.id, None, 80, 24),
        Err(AppError::CredentialsRequired)
    ));
    // Keep without stored credentials stays without credentials.
    assert!(
        !store
            .update(edit(&saved.id, CredentialChange::Keep))
            .unwrap()
            .has_credentials
    );
    let replaced = store
        .update(edit(
            &saved.id,
            CredentialChange::Replace {
                auth: AuthMethod::Password {
                    password: "rotated-secret".into(),
                },
            },
        ))
        .unwrap();
    assert!(replaced.has_credentials);
    assert_eq!(
        stored_password(&store, &saved.id).as_deref(),
        Some("rotated-secret")
    );
}

#[test]
fn edit_unknown_profile_and_invalid_fields_fail() {
    let (_directory, store) = fixture();
    assert!(matches!(
        store.update(edit("missing", CredentialChange::Keep)),
        Err(AppError::SavedConnectionNotFound)
    ));
    let saved = store.save(request(true)).unwrap();
    let bad_name = UpdateConnection {
        name: " ".into(),
        ..edit(&saved.id, CredentialChange::Keep)
    };
    assert!(matches!(
        store.update(bad_name),
        Err(AppError::InvalidInput(_))
    ));
    let bad_host = UpdateConnection {
        host: "bad host".into(),
        ..edit(&saved.id, CredentialChange::Keep)
    };
    assert!(matches!(
        store.update(bad_host),
        Err(AppError::InvalidInput(_))
    ));
}

#[test]
fn route_changes_require_new_credentials_and_legacy_profiles_default_to_direct() {
    let (_dir, store) = fixture();
    let saved = store.save(request(true)).unwrap();
    let mut change = edit(&saved.id, CredentialChange::Keep);
    change.transport = crate::transport::TransportMode::CloudflareAccess;
    assert!(matches!(
        store.update(change),
        Err(AppError::InvalidInput(_))
    ));
    let blob: Vec<u8> = store
        .database()
        .unwrap()
        .query_row(
            "SELECT payload FROM saved_connections WHERE id=?1",
            [&saved.id],
            |r| r.get(0),
        )
        .unwrap();
    let mut old: serde_json::Value = store
        .decode(&format!("profile:{}", saved.id), &blob)
        .unwrap();
    old.as_object_mut().unwrap().remove("transport");
    store
        .database()
        .unwrap()
        .execute(
            "UPDATE saved_connections SET payload=?1 WHERE id=?2",
            params![
                store
                    .encode(&format!("profile:{}", saved.id), &old)
                    .unwrap(),
                saved.id
            ],
        )
        .unwrap();
    assert_eq!(
        store
            .connect_params(&saved.id, None, 80, 24)
            .unwrap()
            .transport,
        crate::transport::TransportMode::Direct
    );
}

#[test]
fn access_tokens_are_encrypted_bound_to_host_and_cannot_be_resurrected_after_forget() {
    let (directory, store) = fixture();
    let value = serde_json::json!({"jwt":"DUMMY_ACCESS_SECRET_12345"});
    assert!(matches!(
        store.save_access("one.example.com", &value, || false),
        Err(AppError::Cancelled)
    ));
    store
        .save_access("one.example.com", &value, || true)
        .unwrap();
    assert_eq!(
        store
            .load_access::<serde_json::Value>("one.example.com")
            .unwrap()
            .unwrap(),
        value
    );
    assert!(!contains(
        &std::fs::read(directory.path().join("connections.sqlite3")).unwrap(),
        "DUMMY_ACCESS_SECRET_12345"
    ));
    let source = host_id("one.example.com", 443);
    let other = host_id("other.example.com", 443);
    store.database().unwrap().execute("INSERT INTO cloudflare_tokens(id,payload,updated_at) SELECT ?1,payload,updated_at FROM cloudflare_tokens WHERE id=?2",params![other,source]).unwrap();
    assert!(matches!(
        store.load_access::<serde_json::Value>("other.example.com"),
        Err(AppError::Storage)
    ));
    store.delete_access("one.example.com").unwrap();
    assert!(matches!(
        store.save_access("one.example.com", &value, || false),
        Err(AppError::Cancelled)
    ));
    assert!(store
        .load_access::<serde_json::Value>("one.example.com")
        .unwrap()
        .is_none());
}
