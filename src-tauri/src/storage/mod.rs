pub mod crypto;
#[cfg(test)]
mod tests;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Wry,
};
use zeroize::Zeroizing;

use crate::{
    error::{AppError, AppResult},
    ssh::{
        client::{AuthMethod, ConnectParams},
        host_key::HostKeyInfo,
    },
};
use crypto::Protector;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveConnection {
    #[serde(default)]
    pub transport: crate::transport::TransportMode,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthMethod,
    pub remember_credentials: bool,
}

/// What to do with the stored credentials when a saved connection is edited.
/// Stored secrets are never sent to the WebView, so "keep" is the only way to
/// retain them without re-entering them.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum CredentialChange {
    Keep,
    Replace { auth: AuthMethod },
    Forget,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateConnection {
    #[serde(default)]
    pub transport: crate::transport::TransportMode,
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: String,
    pub credentials: CredentialChange,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredConnection {
    #[serde(default)]
    pub transport: crate::transport::TransportMode,
    name: String,
    host: String,
    port: u16,
    username: String,
    auth_type: String,
}

/// This is the ONLY saved-profile shape returned to the WebView.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedConnection {
    #[serde(default)]
    pub transport: crate::transport::TransportMode,
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: String,
    pub has_credentials: bool,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

pub struct SavedStore {
    protector: Protector,
    directory: Mutex<Option<PathBuf>>,
    /// One connection, opened and migrated once. Holding its lock also
    /// serializes every read-modify-write on the vault.
    db: Mutex<Option<Connection>>,
}

/// Exclusive access to the open vault database.
struct Db<'a>(MutexGuard<'a, Option<Connection>>);
impl Deref for Db<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.0
            .as_ref()
            .expect("database() opens the connection before returning")
    }
}
impl DerefMut for Db<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.0
            .as_mut()
            .expect("database() opens the connection before returning")
    }
}

/// Counts serialized bytes without keeping them.
struct Counter(usize);
impl std::io::Write for Counter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl SavedStore {
    pub fn new(protector: Protector, directory: Option<PathBuf>) -> Self {
        Self {
            protector,
            directory: Mutex::new(directory),
            db: Mutex::new(None),
        }
    }

    fn database(&self) -> AppResult<Db<'_>> {
        let mut slot = self.db.lock().map_err(|_| AppError::Storage)?;
        if slot.is_none() {
            *slot = Some(self.open()?);
        }
        Ok(Db(slot))
    }

    fn open(&self) -> AppResult<Connection> {
        let mut directory = self.directory.lock().map_err(|_| AppError::Storage)?;
        if directory.is_none() {
            *directory = Some(self.protector.private_directory()?);
        }
        let directory = directory.as_ref().ok_or(AppError::Storage)?;
        std::fs::create_dir_all(directory).map_err(|_| AppError::Storage)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| AppError::Storage)?;
        }
        let path = directory.join("connections.sqlite3");
        let db = Connection::open(&path).map_err(|_| AppError::Storage)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .map_err(|_| AppError::Storage)?;
        }
        db.busy_timeout(Duration::from_secs(5))
            .map_err(|_| AppError::Storage)?;
        let schema_version: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|_| AppError::Storage)?;
        if schema_version > 1 {
            return Err(AppError::Storage);
        }
        db.execute_batch(
            "PRAGMA secure_delete = ON;
            PRAGMA journal_mode = DELETE;
            PRAGMA trusted_schema = OFF;
            PRAGMA auto_vacuum = FULL;
            CREATE TABLE IF NOT EXISTS saved_connections (
                id TEXT PRIMARY KEY NOT NULL, payload BLOB NOT NULL, credentials BLOB,
                created_at INTEGER NOT NULL, last_used_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS trusted_hosts (
                id TEXT PRIMARY KEY NOT NULL, payload BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS cloudflare_tokens (
                id TEXT PRIMARY KEY NOT NULL, payload BLOB NOT NULL, updated_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS transfer_jobs (
                id TEXT PRIMARY KEY NOT NULL, payload BLOB NOT NULL, updated_at INTEGER NOT NULL,
                needs_cleanup INTEGER NOT NULL DEFAULT 0, finished INTEGER NOT NULL DEFAULT 0
            );
            PRAGMA user_version = 1;",
        )
        .map_err(|_| AppError::Storage)?;
        for column in ["needs_cleanup", "finished"] {
            let exists: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('transfer_jobs') WHERE name = ?1",
                    [column],
                    |row| row.get(0),
                )
                .map_err(|_| AppError::Storage)?;
            if exists == 0 {
                db.execute(
                    &format!(
                        "ALTER TABLE transfer_jobs ADD COLUMN {column} INTEGER NOT NULL DEFAULT 0"
                    ),
                    [],
                )
                .map_err(|_| AppError::Storage)?;
            }
        }
        Ok(db)
    }

    fn encode<T: Serialize>(&self, context: &str, data: &T) -> AppResult<Vec<u8>> {
        // Size the buffer exactly first: a growing Vec would free earlier
        // copies of the plaintext without zeroing them.
        let mut size = Counter(0);
        serde_json::to_writer(&mut size, data).map_err(|_| AppError::Storage)?;
        let mut plain = Zeroizing::new(Vec::with_capacity(size.0));
        serde_json::to_writer(&mut *plain, data).map_err(|_| AppError::Storage)?;
        debug_assert_eq!(plain.len(), plain.capacity());
        self.protector.seal(context, &plain)
    }

    pub fn save_access<T: Serialize>(
        &self,
        host: &str,
        value: &T,
        current: impl FnOnce() -> bool,
    ) -> AppResult<()> {
        // `current()` is checked under the same lock as the write, so a
        // concurrent forget cannot be undone by a late save.
        let db = self.database()?;
        if !current() {
            return Err(AppError::Cancelled);
        }
        let id = host_id(host, 443);
        let payload = self.encode(&format!("cloudflare:{id}"), value)?;
        db.execute("INSERT INTO cloudflare_tokens (id,payload,updated_at) VALUES (?1,?2,?3) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload,updated_at=excluded.updated_at", params![id,payload,now()]).map_err(|_| AppError::Storage)?;
        db.execute("DELETE FROM cloudflare_tokens WHERE id NOT IN (SELECT id FROM cloudflare_tokens ORDER BY updated_at DESC,rowid DESC LIMIT 16)", []).map_err(|_| AppError::Storage)?;
        Ok(())
    }
    pub fn load_access<T: serde::de::DeserializeOwned>(&self, host: &str) -> AppResult<Option<T>> {
        let id = host_id(host, 443);
        let payload: Option<Vec<u8>> = self
            .database()?
            .query_row(
                "SELECT payload FROM cloudflare_tokens WHERE id=?1",
                [&id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| AppError::Storage)?;
        payload
            .map(|p| self.decode(&format!("cloudflare:{id}"), &p))
            .transpose()
    }
    pub fn delete_access(&self, host: &str) -> AppResult<()> {
        self.database()?
            .execute(
                "DELETE FROM cloudflare_tokens WHERE id=?1",
                [host_id(host, 443)],
            )
            .map_err(|_| AppError::Storage)?;
        Ok(())
    }

    pub fn delete_access_if<T: serde::de::DeserializeOwned>(
        &self,
        host: &str,
        matches: impl FnOnce(&T) -> bool,
    ) -> AppResult<()> {
        let id = host_id(host, 443);
        let db = self.database()?;
        let payload: Option<Vec<u8>> = db
            .query_row(
                "SELECT payload FROM cloudflare_tokens WHERE id=?1",
                [&id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| AppError::Storage)?;
        if let Some(payload) = payload {
            let record: T = self.decode(&format!("cloudflare:{id}"), &payload)?;
            if matches(&record) {
                db.execute("DELETE FROM cloudflare_tokens WHERE id=?1", [id])
                    .map_err(|_| AppError::Storage)?;
            }
        }
        Ok(())
    }

    pub fn save_transfer<T: Serialize>(
        &self,
        id: &str,
        value: &T,
        needs_cleanup: bool,
        finished: bool,
    ) -> AppResult<()> {
        let payload = self.encode(&format!("transfer:{id}"), value)?;
        let db = self.database()?;
        db.execute("INSERT INTO transfer_jobs (id,payload,updated_at,needs_cleanup,finished) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload, updated_at=excluded.updated_at, needs_cleanup=excluded.needs_cleanup, finished=excluded.finished", params![id, payload, now(), needs_cleanup, finished]).map_err(|_| AppError::Storage)?;
        db.execute("DELETE FROM transfer_jobs WHERE finished = 1 AND needs_cleanup = 0 AND id NOT IN (SELECT id FROM transfer_jobs ORDER BY updated_at DESC LIMIT 50)", []).map_err(|_| AppError::Storage)?;
        Ok(())
    }
    pub fn delete_transfer(&self, id: &str) -> AppResult<()> {
        self.database()?
            .execute("DELETE FROM transfer_jobs WHERE id = ?1", [id])
            .map_err(|_| AppError::Storage)?;
        Ok(())
    }

    pub fn load_transfers<T: serde::de::DeserializeOwned>(&self) -> AppResult<Vec<T>> {
        let db = self.database()?;
        let mut statement = db.prepare("SELECT id,payload FROM transfer_jobs ORDER BY needs_cleanup DESC, finished ASC, updated_at DESC LIMIT 50").map_err(|_| AppError::Storage)?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|_| AppError::Storage)?;
        rows.map(|row| {
            let (id, payload) = row.map_err(|_| AppError::Storage)?;
            self.decode(&format!("transfer:{id}"), &payload)
        })
        .collect()
    }

    fn decode<T: serde::de::DeserializeOwned>(&self, context: &str, data: &[u8]) -> AppResult<T> {
        let plain = Zeroizing::new(self.protector.open(context, data)?);
        serde_json::from_slice(&plain).map_err(|_| AppError::Storage)
    }

    pub fn save(&self, request: SaveConnection) -> AppResult<SavedConnection> {
        let auth_type = auth_type_of(&request.auth)?.to_owned();
        let profile = validated_profile(
            &request.name,
            &request.host,
            request.port,
            &request.username,
            auth_type,
            request.transport,
        )?;
        let connection = ConnectParams {
            host: profile.host.clone(),
            port: profile.port,
            username: profile.username.clone(),
            auth: request.auth,
            cols: 80,
            rows: 24,
            timeout_secs: None,
            keepalive_secs: None,
            term: None,
            transport: profile.transport,
        };
        let id = uuid::Uuid::new_v4().to_string();
        let payload = self.encode(&format!("profile:{id}"), &profile)?;
        let credentials = if request.remember_credentials {
            Some(self.encode(&format!("credential:{id}"), &connection.auth)?)
        } else {
            None
        };
        let created_at = now();
        self.database()?.execute("INSERT INTO saved_connections (id, payload, credentials, created_at) VALUES (?1, ?2, ?3, ?4)", params![id, payload, credentials, created_at])
            .map_err(|_| AppError::Storage)?;
        Ok(profile.summary(id, created_at, None, request.remember_credentials))
    }

    /// Edits a saved connection. Stored credentials can only be kept when the
    /// target (host, port, username) and the auth type are unchanged, so an
    /// edit can never redirect a remembered secret to a different server.
    pub fn update(&self, request: UpdateConnection) -> AppResult<SavedConnection> {
        let UpdateConnection {
            id,
            name,
            host,
            port,
            username,
            auth_type,
            credentials: change,
            transport,
        } = request;
        if auth_type != "password" && auth_type != "privateKey" {
            return Err(AppError::InvalidInput(
                "authentication type is not valid".into(),
            ));
        }
        let profile = validated_profile(&name, &host, port, &username, auth_type, transport)?;

        let mut db = self.database()?;
        let transaction = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| AppError::Storage)?;
        let (payload, stored_credentials, created_at, last_used_at): (
            Vec<u8>,
            Option<Vec<u8>>,
            i64,
            Option<i64>,
        ) = transaction
            .query_row(
                "SELECT payload, credentials, created_at, last_used_at FROM saved_connections WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|_| AppError::Storage)?
            .ok_or(AppError::SavedConnectionNotFound)?;
        let previous: StoredConnection = self.decode(&format!("profile:{id}"), &payload)?;

        let credentials = match change {
            CredentialChange::Forget => None,
            CredentialChange::Replace { auth } => {
                if auth_type_of(&auth)? != profile.auth_type {
                    return Err(AppError::InvalidInput(
                        "the credentials do not match the authentication type".into(),
                    ));
                }
                Some(self.encode(&format!("credential:{id}"), &auth)?)
            }
            CredentialChange::Keep => match stored_credentials {
                None => None,
                Some(blob) => {
                    if !previous.same_target(&profile) || previous.auth_type != profile.auth_type {
                        return Err(AppError::InvalidInput(
                            "enter the credentials again after changing the connection route, host, port, username or authentication type".into(),
                        ));
                    }
                    Some(blob)
                }
            },
        };

        let payload = self.encode(&format!("profile:{id}"), &profile)?;
        transaction
            .execute(
                "UPDATE saved_connections SET payload = ?1, credentials = ?2 WHERE id = ?3",
                params![payload, credentials, id],
            )
            .map_err(|_| AppError::Storage)?;
        transaction.commit().map_err(|_| AppError::Storage)?;
        Ok(profile.summary(id, created_at, last_used_at, credentials.is_some()))
    }

    pub fn list(&self) -> AppResult<Vec<SavedConnection>> {
        let db = self.database()?;
        let mut statement = db.prepare("SELECT id, payload, created_at, last_used_at, credentials IS NOT NULL FROM saved_connections ORDER BY COALESCE(last_used_at, created_at) DESC, rowid DESC").map_err(|_| AppError::Storage)?;
        let rows = statement
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            })
            .map_err(|_| AppError::Storage)?;
        rows.map(|row| {
            let (id, payload, created, used, has_credentials) =
                row.map_err(|_| AppError::Storage)?;
            let data: StoredConnection = self.decode(&format!("profile:{id}"), &payload)?;
            Ok(data.summary(id, created, used, has_credentials))
        })
        .collect()
    }

    pub fn connect_params(
        &self,
        id: &str,
        auth: Option<AuthMethod>,
        cols: u32,
        rows: u32,
    ) -> AppResult<ConnectParams> {
        let db = self.database()?;
        let (payload, credentials): (Vec<u8>, Option<Vec<u8>>) = db
            .query_row(
                "SELECT payload, credentials FROM saved_connections WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| AppError::Storage)?
            .ok_or(AppError::SavedConnectionNotFound)?;
        let profile: StoredConnection = self.decode(&format!("profile:{id}"), &payload)?;
        let auth = match auth {
            Some(auth) => auth,
            None => self.decode(
                &format!("credential:{id}"),
                &credentials.ok_or(AppError::CredentialsRequired)?,
            )?,
        };
        let params = ConnectParams {
            host: profile.host,
            port: profile.port,
            username: profile.username,
            auth,
            cols,
            rows,
            timeout_secs: Some(20),
            keepalive_secs: Some(30),
            term: None,
            transport: profile.transport,
        };
        params.validate()?;
        Ok(params)
    }

    pub fn mark_used(&self, id: &str) -> AppResult<()> {
        self.database()?
            .execute(
                "UPDATE saved_connections SET last_used_at = ?1 WHERE id = ?2",
                params![now(), id],
            )
            .map_err(|_| AppError::Storage)?;
        Ok(())
    }

    pub fn delete(&self, id: &str) -> AppResult<()> {
        let count = self
            .database()?
            .execute("DELETE FROM saved_connections WHERE id = ?1", [id])
            .map_err(|_| AppError::Storage)?;
        if count == 0 {
            return Err(AppError::SavedConnectionNotFound);
        }
        Ok(())
    }

    pub fn host_key(&self, host: &str, port: u16) -> AppResult<Option<HostKeyInfo>> {
        let id = host_id(host, port);
        let payload: Option<Vec<u8>> = self
            .database()?
            .query_row(
                "SELECT payload FROM trusted_hosts WHERE id = ?1",
                [&id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| AppError::Storage)?;
        payload
            .map(|p| self.decode(&format!("host:{id}"), &p))
            .transpose()
    }

    pub fn trust_host(&self, host: &str, port: u16, key: &HostKeyInfo) -> AppResult<()> {
        let id = host_id(host, port);
        let context = format!("host:{id}");
        let mut db = self.database()?;
        let transaction = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| AppError::Storage)?;
        let existing: Option<Vec<u8>> = transaction
            .query_row(
                "SELECT payload FROM trusted_hosts WHERE id = ?1",
                [&id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| AppError::Storage)?;
        if let Some(payload) = existing {
            let expected: HostKeyInfo = self.decode(&context, &payload)?;
            if expected != *key {
                return Err(AppError::HostKeyRejected(
                    "a different key is already trusted for this server".into(),
                ));
            }
        } else {
            let payload = self.encode(&context, key)?;
            transaction
                .execute(
                    "INSERT INTO trusted_hosts (id, payload) VALUES (?1, ?2)",
                    params![id, payload],
                )
                .map_err(|_| AppError::Storage)?;
        }
        transaction.commit().map_err(|_| AppError::Storage)
    }
}

/// Validates the non-secret part of a profile (shared by save and update).
fn validated_profile(
    name: &str,
    host: &str,
    port: u16,
    username: &str,
    auth_type: String,
    transport: crate::transport::TransportMode,
) -> AppResult<StoredConnection> {
    let name = name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(
            "session name must be 1–80 characters".into(),
        ));
    }
    let profile = StoredConnection {
        transport,
        name,
        host: host.trim().to_owned(),
        port,
        username: username.trim().to_owned(),
        auth_type,
    };
    // ConnectParams owns the host/port/username rules; the auth is not
    // inspected by validate(), so a placeholder is enough here.
    ConnectParams {
        host: profile.host.clone(),
        port: profile.port,
        username: profile.username.clone(),
        auth: AuthMethod::Password {
            password: String::new(),
        },
        cols: 80,
        rows: 24,
        timeout_secs: None,
        keepalive_secs: None,
        term: None,
        transport: profile.transport,
    }
    .validate()?;
    Ok(profile)
}

fn auth_type_of(auth: &AuthMethod) -> AppResult<&'static str> {
    match auth {
        AuthMethod::Password { password } => {
            if password.len() > 16 * 1024 {
                return Err(AppError::InvalidInput("password is too large".into()));
            }
            Ok("password")
        }
        AuthMethod::PrivateKey {
            private_key,
            passphrase,
        } => {
            if private_key.trim().is_empty()
                || private_key.len() > 256 * 1024
                || passphrase.as_ref().is_some_and(|p| p.len() > 16 * 1024)
            {
                return Err(AppError::InvalidInput(
                    "private key or passphrase is invalid".into(),
                ));
            }
            Ok("privateKey")
        }
    }
}

impl StoredConnection {
    /// Same server and account (host compared like trusted host keys).
    fn same_target(&self, other: &StoredConnection) -> bool {
        self.transport == other.transport
            && host_id(&self.host, self.port) == host_id(&other.host, other.port)
            && self.username == other.username
    }

    fn summary(
        &self,
        id: String,
        created_at: i64,
        last_used_at: Option<i64>,
        has_credentials: bool,
    ) -> SavedConnection {
        SavedConnection {
            id,
            transport: self.transport,
            name: self.name.clone(),
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
            auth_type: self.auth_type.clone(),
            has_credentials,
            created_at,
            last_used_at,
        }
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn host_id(host: &str, port: u16) -> String {
    let host = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    let digest = Sha256::digest(format!("{host}\0{port}"));
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("connection-vault")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            let protector = Protector::android(
                api.register_android_plugin("com.pocketxterm.app", "SecureStoragePlugin")?,
            );
            #[cfg(not(target_os = "android"))]
            let protector = {
                let _ = api;
                Protector::desktop()
            };
            #[cfg(target_os = "android")]
            let directory = None;
            #[cfg(not(target_os = "android"))]
            let directory = Some(app.path().app_local_data_dir()?.join("vault"));
            let store = Arc::new(SavedStore::new(protector, directory));
            app.manage(Arc::clone(&store));
            app.manage(crate::state::AppState {
                sessions: Arc::default(),
                known_hosts: Arc::new(crate::ssh::host_key::KnownHosts::persistent(store)),
            });
            Ok(())
        })
        .build()
}
