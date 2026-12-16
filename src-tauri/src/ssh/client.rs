//! russh client handler, connection and authentication.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::{decode_secret_key, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::events::{EventSink, SessionEvent};
use super::host_key::{self, HostKeyInfo, KnownHosts, Verdict};
use crate::error::{AppError, AppResult};
use crate::sessions::ConnectionState;

/// How long we wait for the user to accept or reject an unknown host key.
const HOST_KEY_PROMPT_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Deserialize, Serialize, Clone)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AuthMethod {
    Password {
        password: String,
    },
    #[serde(rename_all = "camelCase")]
    PrivateKey {
        /// OpenSSH / PEM / PPK private key text.
        private_key: String,
        passphrase: Option<String>,
    },
}

impl Drop for AuthMethod {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        match self {
            Self::Password { password } => password.zeroize(),
            Self::PrivateKey {
                private_key,
                passphrase,
            } => {
                private_key.zeroize();
                if let Some(passphrase) = passphrase {
                    passphrase.zeroize();
                }
            }
        }
    }
}

// Never print secrets, even in debug logs.
impl std::fmt::Debug for AuthMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthMethod::Password { .. } => f.write_str("Password(<redacted>)"),
            AuthMethod::PrivateKey { .. } => f.write_str("PrivateKey(<redacted>)"),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ConnectParams {
    #[serde(default)]
    pub transport: crate::transport::TransportMode,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthMethod,
    pub timeout_secs: Option<u64>,
    pub keepalive_secs: Option<u64>,
    pub cols: u32,
    pub rows: u32,
    pub term: Option<String>,
}

impl ConnectParams {
    pub fn validate(&self) -> AppResult<()> {
        if self.transport == crate::transport::TransportMode::CloudflareAccess {
            crate::cloudflare::validate_hostname(&self.host)?;
        }
        let host = self.host.trim();
        if host.is_empty()
            || host.len() > 253
            || host.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(AppError::InvalidInput("hostname is not valid".into()));
        }
        if self.port == 0 {
            return Err(AppError::InvalidInput(
                "port must be between 1 and 65535".into(),
            ));
        }
        if self.username.trim().is_empty()
            || self.username.len() > 256
            || self.username.chars().any(char::is_control)
        {
            return Err(AppError::InvalidInput("username is not valid".into()));
        }
        if !(1..=1000).contains(&self.cols) || !(1..=1000).contains(&self.rows) {
            return Err(AppError::InvalidInput(
                "terminal size is out of range".into(),
            ));
        }
        if let Some(term) = &self.term {
            if term.is_empty()
                || term.len() > 64
                || !term
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
            {
                return Err(AppError::InvalidInput("terminal type is not valid".into()));
            }
        }
        Ok(())
    }

    /// Host string usable with `TcpStream::connect` (IPv6 literals unbracketed).
    pub fn host_for_dial(&self) -> &str {
        self.host
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
    }
}

/// Where the session task waits for the user's host key decision.
#[derive(Default)]
pub struct HostKeyPrompt {
    responder: Mutex<Option<oneshot::Sender<bool>>>,
    cancelled: AtomicBool,
    network: tokio_util::sync::CancellationToken,
}

impl HostKeyPrompt {
    fn arm(&self) -> oneshot::Receiver<bool> {
        let (tx, rx) = oneshot::channel();
        let mut responder = self.responder.lock().unwrap_or_else(|p| p.into_inner());
        if self.cancelled.load(Ordering::Acquire) {
            let _ = tx.send(false);
        } else {
            *responder = Some(tx);
        }
        rx
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.network.cancel();
        self.respond(false);
    }

    pub fn cleanup(self: &Arc<Self>) -> ConnectionCleanup {
        ConnectionCleanup(self.clone())
    }

    /// Returns false when no prompt is pending.
    pub fn respond(&self, accept: bool) -> bool {
        let tx = self
            .responder
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        match tx {
            Some(tx) => tx.send(accept).is_ok(),
            None => false,
        }
    }
}

pub struct ConnectionCleanup(Arc<HostKeyPrompt>);
impl Drop for ConnectionCleanup {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub struct ClientHandler {
    host: String,
    trust_host: String,
    port: u16,
    known_hosts: Arc<KnownHosts>,
    prompt: Arc<HostKeyPrompt>,
    events: EventSink,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let presented = HostKeyInfo::from_server_key(server_key);
        let (known_hosts, host, port) = (
            Arc::clone(&self.known_hosts),
            self.trust_host.clone(),
            self.port,
        );
        let stored = tokio::task::spawn_blocking(move || known_hosts.get(&host, port))
            .await
            .map_err(|_| host_storage_error())?
            .map_err(|_| host_storage_error())?;
        if self.prompt.cancelled.load(Ordering::Acquire) {
            return Ok(false);
        }
        match host_key::verify(stored.as_ref(), &presented) {
            Verdict::Trusted => Ok(true),
            Verdict::Mismatch { expected } => {
                tracing::warn!(host = %self.host, port = self.port, "host key mismatch; connection blocked");
                self.events.send(SessionEvent::HostKeyMismatch {
                    host: self.host.clone(),
                    port: self.port,
                    expected,
                    presented,
                });
                Ok(false)
            }
            Verdict::Unknown => {
                let decision = self.prompt.arm();
                self.events
                    .state(ConnectionState::AwaitingHostVerification, None);
                self.events.send(SessionEvent::HostKeyUnknown {
                    host: self.host.clone(),
                    port: self.port,
                    key: presented.clone(),
                });
                // Dropped sender (session closed) or timeout both mean "reject".
                let accepted = matches!(
                    tokio::time::timeout(HOST_KEY_PROMPT_TIMEOUT, decision).await,
                    Ok(Ok(true))
                );
                if accepted {
                    let (known_hosts, host, port) = (
                        Arc::clone(&self.known_hosts),
                        self.trust_host.clone(),
                        self.port,
                    );
                    tokio::task::spawn_blocking(move || known_hosts.trust(&host, port, presented))
                        .await
                        .map_err(|_| host_storage_error())?
                        .map_err(|_| host_storage_error())?;
                }
                self.events.state(ConnectionState::Connecting, None);
                Ok(accepted)
            }
        }
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.events.send(SessionEvent::Banner {
            text: banner.to_owned(),
        });
        Ok(())
    }
}

fn host_storage_error() -> russh::Error {
    russh::Error::IO(std::io::Error::other(
        "secure host key storage is unavailable",
    ))
}

/// Opens the TCP connection, verifies the host key and authenticates.
pub async fn connect_and_authenticate(
    params: &ConnectParams,
    known_hosts: Arc<KnownHosts>,
    prompt: Arc<HostKeyPrompt>,
    events: EventSink,
    interactive: bool,
) -> AppResult<client::Handle<ClientHandler>> {
    let config = Arc::new(client::Config {
        // Remote shells can legitimately be idle for a long time.
        inactivity_timeout: None,
        keepalive_interval: params
            .keepalive_secs
            .filter(|s| *s > 0)
            .map(Duration::from_secs),
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    });

    let network_cancel = prompt.network.child_token();
    let handler = ClientHandler {
        host: params.host.trim().to_owned(),
        trust_host: crate::transport::trust_host(params.transport, &params.host),
        port: params.port,
        known_hosts,
        prompt,
        events: events.clone(),
    };

    // The timeout covers TCP + key exchange but not the time the user spends
    // reading the host key prompt, which has its own limit.
    let timeout = Duration::from_secs(params.timeout_secs.unwrap_or(20).clamp(3, 120));
    let socket = crate::transport::connect(
        params.transport,
        params.host_for_dial(),
        params.port,
        interactive,
    )
    .await?;
    let socket = crate::transport::cancellable(socket, network_cancel);
    let dial = client::connect_stream(config, socket, handler);
    let mut handle = match tokio::time::timeout(timeout + HOST_KEY_PROMPT_TIMEOUT, dial).await {
        Err(_) => return Err(AppError::Timeout),
        Ok(Err(russh::Error::UnknownKey)) => {
            return Err(AppError::HostKeyRejected(
                "the server host key was not trusted".into(),
            ))
        }
        Ok(Err(e)) => return Err(e.into()),
        Ok(Ok(h)) => h,
    };

    events.state(ConnectionState::AwaitingAuthentication, None);
    let user = params.username.trim().to_owned();
    let ok = match &params.auth {
        AuthMethod::Password { password } => auth_password(&mut handle, &user, password).await?,
        AuthMethod::PrivateKey {
            private_key,
            passphrase,
        } => {
            let key =
                decode_secret_key(private_key, passphrase.as_deref().filter(|p| !p.is_empty()))
                    .map_err(|e| AppError::PrivateKey(describe_key_error(&e)))?;
            let hash = handle.best_supported_rsa_hash().await?.flatten();
            let res = handle
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await?;
            res.success()
        }
    };

    if !ok {
        let _ = handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
        return Err(AppError::Authentication(
            "the server rejected the credentials".into(),
        ));
    }
    Ok(handle)
}

/// Password auth, falling back to keyboard-interactive (many servers only
/// enable the latter). Interactive prompts are answered with the password only
/// when the server asks exactly one hidden question; anything else fails
/// instead of guessing.
async fn auth_password(
    handle: &mut client::Handle<ClientHandler>,
    user: &str,
    password: &str,
) -> AppResult<bool> {
    if let AuthResult::Success = handle.authenticate_password(user, password).await? {
        return Ok(true);
    }

    let mut response = handle
        .authenticate_keyboard_interactive_start(user, None::<String>)
        .await?;
    // Servers may send a few empty info requests; never loop forever.
    for _ in 0..4 {
        response = match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let answers = match prompts.as_slice() {
                    [] => vec![],
                    [p] if !p.echo => vec![password.to_owned()],
                    _ => return Ok(false),
                };
                handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await?
            }
        };
    }
    Ok(false)
}

fn describe_key_error(e: &russh::keys::Error) -> String {
    let text = e.to_string();
    let lower = text.to_ascii_lowercase();
    if lower.contains("encrypted") || lower.contains("passphrase") || lower.contains("decrypt") {
        "the key is encrypted or the passphrase is wrong".into()
    } else {
        "could not read the private key; check its format and passphrase".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> ConnectParams {
        ConnectParams {
            host: "example.com".into(),
            port: 22,
            username: "root".into(),
            auth: AuthMethod::Password {
                password: "secret".into(),
            },
            timeout_secs: None,
            keepalive_secs: None,
            cols: 80,
            rows: 24,
            term: None,
            transport: crate::transport::TransportMode::Direct,
        }
    }

    #[test]
    fn accepts_valid_params() {
        assert!(params().validate().is_ok());
        let mut p = params();
        p.host = "[2001:db8::1]".into();
        assert!(p.validate().is_ok());
        assert_eq!(p.host_for_dial(), "2001:db8::1");
    }

    #[test]
    fn rejects_bad_params() {
        let mut p = params();
        p.host = "bad host".into();
        assert!(p.validate().is_err());
        let mut p = params();
        p.port = 0;
        assert!(p.validate().is_err());
        let mut p = params();
        p.username = "a\nb".into();
        assert!(p.validate().is_err());
        let mut p = params();
        p.term = Some("xterm; rm -rf /".into());
        assert!(p.validate().is_err());
    }

    #[test]
    fn debug_redacts_secrets() {
        let text = format!("{:?}", params());
        assert!(!text.contains("secret"));
        assert!(text.contains("redacted"));
    }

    #[test]
    fn host_key_prompt_roundtrip() {
        let prompt = HostKeyPrompt::default();
        assert!(!prompt.respond(true), "no prompt pending yet");
        let mut rx = prompt.arm();
        assert!(prompt.respond(true));
        assert_eq!(rx.try_recv().ok(), Some(true));
        assert!(!prompt.respond(false), "prompt is single-use");
    }

    #[test]
    fn cancelling_key_verification_releases_pending_and_future_waiters() {
        let prompt = HostKeyPrompt::default();
        let mut pending = prompt.arm();
        prompt.cancel();
        assert!(!pending.try_recv().unwrap());
        let mut later = prompt.arm();
        assert!(!later.try_recv().unwrap());
        assert!(!prompt.respond(true));
    }
}
