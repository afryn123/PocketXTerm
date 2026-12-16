mod auth;
mod ws;
use crate::{
    error::{AppError, AppResult},
    storage::SavedStore,
    transport::Stream,
};
pub use auth::validate_hostname;
use auth::{AppInfo, TokenRecord};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};
use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Wry,
};
use tokio::sync::{watch, Mutex as AsyncMutex, OnceCell};
use tokio_util::sync::CancellationToken;

static STORE: OnceLock<Arc<SavedStore>> = OnceLock::new();
static AUTH_COMMIT: Mutex<()> = Mutex::new(());
static ENTRIES: OnceLock<Mutex<HashMap<String, Arc<Entry>>>> = OnceLock::new();
static AUTH_SCOPES: OnceLock<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>> = OnceLock::new();
#[cfg(target_os = "android")]
static PLATFORM: OnceLock<tauri::plugin::PluginHandle<Wry>> = OnceLock::new();

#[derive(Default)]
struct AuthState {
    info: Option<AppInfo>,
    token: Option<Arc<TokenRecord>>,
    required: bool,
    busy: bool,
    error: Option<String>,
}
struct Entry {
    host: String,
    state: Mutex<AuthState>,
    gate: AsyncMutex<()>,
    loaded: OnceCell<()>,
    changed: watch::Sender<u64>,
    epoch: AtomicU64,
    touched: AtomicU64,
    waiters: AtomicUsize,
    login_cancel: Mutex<CancellationToken>,
    connections: Mutex<CancellationToken>,
}
impl Entry {
    fn new(host: String) -> Self {
        Self {
            host,
            state: Mutex::new(AuthState::default()),
            gate: AsyncMutex::new(()),
            loaded: OnceCell::new(),
            changed: watch::channel(0).0,
            epoch: AtomicU64::new(0),
            touched: AtomicU64::new(auth::now()),
            waiters: AtomicUsize::new(0),
            login_cancel: Mutex::new(CancellationToken::new()),
            connections: Mutex::new(CancellationToken::new()),
        }
    }
    fn state(&self) -> std::sync::MutexGuard<'_, AuthState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn notify(&self) {
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
    }
    fn valid_token(&self) -> Option<Arc<TokenRecord>> {
        self.state()
            .token
            .as_ref()
            .filter(|t| t.expires > auth::now() + 30)
            .cloned()
    }
    fn connection_cancel(&self) -> CancellationToken {
        self.connections
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .child_token()
    }
}
fn entries() -> &'static Mutex<HashMap<String, Arc<Entry>>> {
    ENTRIES.get_or_init(Mutex::default)
}
fn entry(host: &str) -> AppResult<Arc<Entry>> {
    let host = validate_hostname(host)?;
    let mut map = entries().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(value) = map.get(&host) {
        value.touched.store(auth::now(), Ordering::Relaxed);
        return Ok(value.clone());
    }
    if map.len() >= 16 {
        let oldest = map
            .iter()
            .filter(|(_, e)| {
                Arc::strong_count(e) == 1
                    && !e.state().busy
                    && e.waiters.load(Ordering::Relaxed) == 0
            })
            .min_by_key(|(_, e)| e.touched.load(Ordering::Relaxed))
            .map(|(h, _)| h.clone());
        if let Some(oldest) = oldest {
            map.remove(&oldest);
        } else {
            return Err(AppError::Cloudflare(
                "too many active Cloudflare destinations".into(),
            ));
        }
    }
    let value = Arc::new(Entry::new(host.clone()));
    map.insert(host, value.clone());
    Ok(value)
}
fn store() -> AppResult<Arc<SavedStore>> {
    STORE.get().cloned().ok_or(AppError::Storage)
}

fn scope_gate(info: &AppInfo) -> AppResult<Arc<AsyncMutex<()>>> {
    let key = format!("{}\0{}", info.auth_domain, info.audience);
    let mut gates = AUTH_SCOPES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(gate) = gates.get(&key) {
        return Ok(gate.clone());
    }
    if gates.len() >= 16 {
        let idle = gates
            .iter()
            .find(|(_, gate)| Arc::strong_count(gate) == 1)
            .map(|(key, _)| key.clone());
        if let Some(idle) = idle {
            gates.remove(&idle);
        } else {
            return Err(AppError::Cloudflare(
                "too many pending Cloudflare sign-ins".into(),
            ));
        }
    }
    let gate = Arc::new(AsyncMutex::new(()));
    gates.insert(key, gate.clone());
    Ok(gate)
}
fn scope_token(info: &AppInfo) -> Option<Arc<TokenRecord>> {
    entries()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
        .find_map(|entry| {
            let state = entry.state();
            state
                .token
                .as_ref()
                .filter(|t| {
                    !state.required
                        && t.expires > auth::now() + 30
                        && t.info.auth_domain == info.auth_domain
                        && t.info.audience == info.audience
                })
                .cloned()
        })
}
fn publish_scope(token: &TokenRecord) {
    for entry in entries().lock().unwrap_or_else(|p| p.into_inner()).values() {
        let mut state = entry.state();
        if let Some(info) = state
            .info
            .as_ref()
            .filter(|info| {
                state.required
                    && info.auth_domain == token.info.auth_domain
                    && info.audience == token.info.audience
            })
            .cloned()
        {
            state.token = Some(Arc::new(TokenRecord {
                info,
                jwt: token.jwt.clone(),
                expires: token.expires,
            }));
            state.required = false;
            state.error = None;
            entry.notify();
        }
    }
}

async fn load(entry: &Arc<Entry>) -> AppResult<()> {
    entry
        .loaded
        .get_or_try_init(|| async {
            let store = store()?;
            let host = entry.host.clone();
            let epoch = entry.epoch.load(Ordering::Acquire);
            let record =
                tokio::task::spawn_blocking(move || store.load_access::<TokenRecord>(&host))
                    .await
                    .map_err(|_| AppError::Storage)??;
            if let Some(record) = record {
                if record.info.host != entry.host || record.expires <= auth::now() + 30 {
                    delete_saved(&entry.host).await?;
                } else {
                    // A valid vault ciphertext still needs JWT signature/expiry validation.
                    match auth::verify_token(&record.info, record.jwt.clone()).await {
                        Ok(token) => {
                            let mut state = entry.state();
                            if entry.epoch.load(Ordering::Acquire) != epoch {
                                return Err(AppError::Cancelled);
                            }
                            state.info = Some(token.info.clone());
                            state.token = Some(Arc::new(token));
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Ok::<_, AppError>(())
        })
        .await?;
    Ok(())
}
async fn reject_token(host: &str, rejected: Option<Arc<TokenRecord>>) -> AppResult<()> {
    let Some(rejected) = rejected else {
        return delete_saved(host).await;
    };
    let mut hosts = vec![host.to_owned()];
    for entry in entries().lock().unwrap_or_else(|p| p.into_inner()).values() {
        let mut state = entry.state();
        if state.token.as_ref().is_some_and(|t| {
            t.jwt == rejected.jwt
                && t.info.auth_domain == rejected.info.auth_domain
                && t.info.audience == rejected.info.audience
        }) {
            state.token = None;
            hosts.push(entry.host.clone());
            entry.notify();
        }
    }
    hosts.sort();
    hosts.dedup();
    let store = store()?;
    tokio::task::spawn_blocking(move || {
        for host in hosts {
            store.delete_access_if::<TokenRecord>(&host, |record| record.jwt == rejected.jwt)?;
        }
        Ok::<_, AppError>(())
    })
    .await
    .map_err(|_| AppError::Storage)?
}

async fn delete_saved(host: &str) -> AppResult<()> {
    let store = store()?;
    let host = host.to_owned();
    tokio::task::spawn_blocking(move || store.delete_access(&host))
        .await
        .map_err(|_| AppError::Storage)?
}

struct Waiting(Arc<Entry>);
impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.waiters.fetch_sub(1, Ordering::Relaxed);
    }
}
async fn wait_for_login(entry: &Arc<Entry>) -> AppResult<Arc<TokenRecord>> {
    entry.waiters.fetch_add(1, Ordering::Relaxed);
    let _waiting = Waiting(entry.clone());
    let mut changed = entry.changed.subscribe();
    let waiting = async {
        loop {
            {
                let state = entry.state();
                if !state.required {
                    if let Some(token) = state
                        .token
                        .as_ref()
                        .filter(|t| t.expires > auth::now() + 30)
                    {
                        return Ok(token.clone());
                    }
                }
                if !state.busy {
                    if let Some(error) = &state.error {
                        return Err(AppError::Cloudflare(error.clone()));
                    }
                }
            }
            changed.changed().await.map_err(|_| AppError::Cancelled)?;
        }
    };
    tokio::time::timeout(Duration::from_secs(200), waiting)
        .await
        .map_err(|_| AppError::Timeout)?
}

pub async fn connect(host: &str, interactive: bool) -> AppResult<Stream> {
    let entry = entry(host)?;
    let cancel = entry.connection_cancel();
    let connection = async {
        load(&entry).await?;
        for _ in 0..3 {
            let saved = entry.valid_token();
            match ws::open(&entry.host, saved.as_ref().map(|t| t.jwt.as_str())).await {
                Ok(socket) => {
                    {
                        let mut state = entry.state();
                        state.required = false;
                        state.error = None;
                    }
                    return Ok(
                        Box::new(ws::TunnelStream::new(socket, cancel.clone(), entry.clone()))
                            as Stream,
                    );
                }
                Err(ws::OpenError::Failure(error)) => return Err(error),
                Err(ws::OpenError::LoginRequired) => {}
            }
            let gate = entry.gate.lock().await;
            // A parallel login may have replaced the token while this handshake
            // was in flight. Never invalidate that newer successful login.
            if entry
                .valid_token()
                .as_ref()
                .is_some_and(|current| !saved.as_ref().is_some_and(|old| Arc::ptr_eq(current, old)))
            {
                drop(gate);
                continue;
            }
            entry.state().token = None;
            reject_token(&entry.host, saved).await?;
            let info = auth::discover(&entry.host).await?;
            {
                let mut state = entry.state();
                state.info = Some(info);
                state.required = true;
                state.error = None;
            }
            entry.notify();
            drop(gate);
            if !interactive {
                return Err(AppError::CloudflareLoginRequired);
            }
            wait_for_login(&entry).await?;
        }
        Err(AppError::CloudflareLoginRequired)
    };
    tokio::select! { biased; _ = cancel.cancelled() => Err(AppError::Cancelled), result = connection => result }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    host: String,
    login_required: bool,
    busy: bool,
    authenticated: bool,
    expires_at: Option<u64>,
    message: Option<String>,
}
#[tauri::command]
pub fn cloudflare_status() -> Vec<AuthStatus> {
    entries()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
        .map(|entry| {
            let mut state = entry.state();
            if state
                .token
                .as_ref()
                .is_some_and(|t| t.expires <= auth::now() + 30)
            {
                state.token = None;
            }
            AuthStatus {
                host: entry.host.clone(),
                login_required: state.required,
                busy: state.busy,
                authenticated: state.token.is_some() && !state.required,
                expires_at: state.token.as_ref().map(|t| t.expires),
                message: state.error.clone(),
            }
        })
        .collect()
}

struct LoginGuard(Arc<Entry>);
impl Drop for LoginGuard {
    fn drop(&mut self) {
        self.0.state().busy = false;
        self.0.notify();
    }
}
#[tauri::command]
pub async fn cloudflare_login(host: String, remember: bool) -> AppResult<()> {
    let entry = entry(&host)?;
    let observed = *entry.changed.borrow();
    let observed_epoch = entry.epoch.load(Ordering::Acquire);
    let _gate = tokio::time::timeout(Duration::from_secs(205), entry.gate.lock())
        .await
        .map_err(|_| AppError::Timeout)?;
    if entry.epoch.load(Ordering::Acquire) != observed_epoch {
        return Err(AppError::Cancelled);
    }
    if *entry.changed.borrow() != observed {
        if let Some(error) = entry.state().error.clone() {
            return Err(AppError::Cloudflare(error));
        }
    }
    load(&entry).await?;
    if entry.valid_token().is_some() && !entry.state().required {
        return Ok(());
    }
    let epoch = entry.epoch.load(Ordering::Acquire);
    let cancel = CancellationToken::new();
    *entry.login_cancel.lock().unwrap_or_else(|p| p.into_inner()) = cancel.clone();
    {
        let mut state = entry.state();
        state.required = true;
        state.busy = true;
        state.error = None;
    }
    entry.notify();
    let _guard = LoginGuard(entry.clone());
    let result = async {
        let info = auth::discover(&entry.host).await?;
        let scope = scope_gate(&info)?;
        let _scope_guard = scope.lock_owned().await;
        let token = if let Some(shared) = scope_token(&info) {
            Arc::new(TokenRecord {
                info: info.clone(),
                jwt: shared.jwt.clone(),
                expires: shared.expires,
            })
        } else {
            let exchange = auth::Exchange::new(&info)?;
            crate::background::work_started()?;
            open_browser(exchange.browser_url.as_str()).await?;
            Arc::new(exchange.receive(&info, cancel.clone()).await?)
        };
        if entry.epoch.load(Ordering::Acquire) != epoch {
            return Err(AppError::Cancelled);
        }
        let store = store()?;
        let copied_entry = entry.clone();
        let copied_token = token.clone();
        let copied_host = entry.host.clone();
        // The epoch check is inside the same vault lock as the write. Forgetting
        // login cannot race a late blocking save and resurrect a deleted token.
        tokio::task::spawn_blocking(move || {
            if remember {
                store.save_access(&copied_host, &*copied_token, || {
                    copied_entry.epoch.load(Ordering::Acquire) == epoch
                })
            } else {
                store.delete_access(&copied_host)
            }
        })
        .await
        .map_err(|_| AppError::Storage)??;
        {
            // Linearize completion against cancel/forget before sharing this login.
            let _commit = AUTH_COMMIT.lock().unwrap_or_else(|p| p.into_inner());
            if entry.epoch.load(Ordering::Acquire) != epoch {
                return Err(AppError::Cancelled);
            }
            {
                let mut state = entry.state();
                state.info = Some(info);
                state.token = Some(token.clone());
                state.required = false;
                state.error = None;
            }
            publish_scope(&token);
        }
        Ok(())
    };
    let outcome = tokio::select! { biased; _ = cancel.cancelled() => Err(AppError::Cancelled), result = tokio::time::timeout(Duration::from_secs(200), result) => result.unwrap_or(Err(AppError::Timeout)) };
    let outcome = outcome.map_err(|error| match error {
        AppError::Cancelled => AppError::Cloudflare("sign-in was cancelled".into()),
        other => other,
    });
    match &outcome {
        Err(error) => entry.state().error = Some(error.to_string()),
        // Android does not let a background app bring itself to the front, so
        // offer a notification that returns to the waiting terminal.
        Ok(()) => notify_signed_in().await,
    }
    entry.notify();
    outcome
}

async fn notify_signed_in() {
    #[cfg(target_os = "android")]
    if let Some(platform) = PLATFORM.get() {
        let _ = platform
            .run_mobile_plugin_async::<serde_json::Value>("signedIn", ())
            .await;
    }
}

fn stop_login(entry: &Arc<Entry>, forget: bool) {
    let _commit = AUTH_COMMIT.lock().unwrap_or_else(|p| p.into_inner());
    {
        let mut state = entry.state();
        if !forget
            && !state.required
            && state
                .token
                .as_ref()
                .is_some_and(|t| t.expires > auth::now() + 30)
        {
            return;
        }
        entry.epoch.fetch_add(1, Ordering::AcqRel);
        if forget {
            state.token = None;
            state.info = None;
        }
        state.required = false;
        state.error = if forget {
            None
        } else {
            Some("Cloudflare login cancelled".into())
        };
    }
    entry
        .login_cancel
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .cancel();
    entry.notify();
}
#[tauri::command]
pub fn cloudflare_cancel_login(host: String) -> AppResult<()> {
    let entry = entry(&host)?;
    stop_login(&entry, false);
    Ok(())
}
#[tauri::command]
pub async fn cloudflare_forget(host: String) -> AppResult<()> {
    let entry = entry(&host)?;
    stop_login(&entry, true);
    {
        let mut connections = entry.connections.lock().unwrap_or_else(|p| p.into_inner());
        connections.cancel();
        *connections = CancellationToken::new();
    }
    let _gate = entry.gate.lock().await;
    {
        let mut state = entry.state();
        state.token = None;
        state.info = None;
        state.required = false;
        state.error = None;
    }
    delete_saved(&entry.host).await?;
    entry.notify();
    Ok(())
}
#[cfg(target_os = "android")]
pub fn active_logins() -> usize {
    entries()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
        .filter(|e| e.state().busy)
        .count()
}

pub async fn notify_login_required() {
    #[cfg(target_os = "android")]
    if let Some(platform) = PLATFORM.get() {
        let _ = platform
            .run_mobile_plugin_async::<serde_json::Value>("attention", ())
            .await;
    }
}

pub fn cancel_all() {
    let hosts: Vec<_> = entries()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .keys()
        .cloned()
        .collect();
    for host in hosts {
        let _ = cloudflare_cancel_login(host);
    }
}

async fn open_browser(url: &str) -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        let _: serde_json::Value = PLATFORM
            .get()
            .ok_or(AppError::SessionClosed)?
            .run_mobile_plugin_async("browser", serde_json::json!({"url": url}))
            .await
            .map_err(|_| {
                AppError::Cloudflare("open the app to sign in through the browser".into())
            })?;
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("rundll32.exe")
            .arg("url.dll,FileProtocolHandler")
            .arg(url)
            .creation_flags(0x08000000)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|_| AppError::Cloudflare("could not open your browser".into()))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "android", windows)))]
    {
        let _ = url;
        Err(AppError::Cloudflare(
            "browser login is supported on Android and Windows".into(),
        ))
    }
}
pub async fn require_warp() -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Network {
            vpn_active: bool,
        }
        let network: Network = PLATFORM
            .get()
            .ok_or(AppError::SessionClosed)?
            .run_mobile_plugin_async("warpReady", ())
            .await
            .map_err(|_| {
                AppError::Cloudflare(
                    "could not verify VPN routing; open Cloudflare One Client".into(),
                )
            })?;
        if !network.vpn_active {
            return Err(AppError::Cloudflare(
                "activate Cloudflare One Client for your organization before using the WARP route"
                    .into(),
            ));
        }
    }
    // Desktop development uses the OS routes; organization enrollment cannot be
    // inferred from a generic VPN interface on either platform.
    Ok(())
}

#[tauri::command]
pub async fn cloudflare_open_warp() -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        let _: serde_json::Value = PLATFORM
            .get()
            .ok_or(AppError::SessionClosed)?
            .run_mobile_plugin_async("warp", ())
            .await
            .map_err(|_| {
                AppError::Cloudflare("could not open Cloudflare One Client or VPN settings".into())
            })?;
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        Err(AppError::Cloudflare(
            "activate the official Cloudflare One Client on this device".into(),
        ))
    }
}

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("cloudflare-platform")
        .setup(|app, api| {
            let _ = auth::tls_provider().install_default();
            let _ = STORE.set(app.state::<Arc<SavedStore>>().inner().clone());
            #[cfg(target_os = "android")]
            {
                let _ = PLATFORM.set(
                    api.register_android_plugin("com.pocketxterm.app", "CloudflarePlatformPlugin")?,
                );
            }
            #[cfg(not(target_os = "android"))]
            let _ = api;
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::auth;
    use super::*;
    #[tokio::test]
    async fn waiters_wake_after_login_or_cancel_and_release_their_count() {
        let entry = Arc::new(Entry::new("waiting.example.com".into()));
        entry.state().required = true;
        let copied = entry.clone();
        let task = tokio::spawn(async move { wait_for_login(&copied).await });
        tokio::task::yield_now().await;
        {
            let mut s = entry.state();
            s.token = Some(Arc::new(TokenRecord {
                info: AppInfo {
                    host: entry.host.clone(),
                    auth_domain: "team.cloudflareaccess.com".into(),
                    audience: "test".into(),
                },
                jwt: "DUMMY_TOKEN".into(),
                expires: auth::now() + 3600,
            }));
            s.required = false;
        }
        entry.notify();
        assert!(task.await.unwrap().is_ok());
        assert_eq!(entry.waiters.load(Ordering::Relaxed), 0);
        {
            let mut s = entry.state();
            s.token = None;
            s.required = true;
        }
        let copied = entry.clone();
        let task = tokio::spawn(async move { wait_for_login(&copied).await });
        tokio::task::yield_now().await;
        entry.state().error = Some("cancelled".into());
        entry.notify();
        assert!(tokio::time::timeout(Duration::from_millis(500), task)
            .await
            .unwrap()
            .unwrap()
            .is_err());
        assert_eq!(entry.waiters.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn sharing_login_is_bound_to_verified_application_scope() {
        let suffix = uuid::Uuid::new_v4().to_string();
        let aud = suffix.clone();
        let a = entry(&format!("a-{suffix}.example.com")).unwrap();
        let b = entry(&format!("b-{suffix}.example.com")).unwrap();
        for e in [&a, &b] {
            let mut s = e.state();
            s.required = true;
            s.info = Some(AppInfo {
                host: e.host.clone(),
                auth_domain: "scope-test.cloudflareaccess.com".into(),
                audience: aud.clone(),
            });
        }
        let info = a.state().info.clone().unwrap();
        let record = TokenRecord {
            info: info.clone(),
            jwt: "DUMMY_SCOPE_TOKEN".into(),
            expires: auth::now() + 3600,
        };
        let first = scope_gate(&info).unwrap();
        assert!(Arc::ptr_eq(&first, &scope_gate(&info).unwrap()));
        publish_scope(&record);
        assert!(a.valid_token().is_some());
        assert_eq!(b.valid_token().unwrap().info.host, b.host);
        let mut wrong = info.clone();
        wrong.audience = "different-app".into();
        assert!(scope_token(&wrong).is_none());
        wrong = info;
        wrong.auth_domain = "other.cloudflareaccess.com".into();
        assert!(scope_token(&wrong).is_none());
        let mut map = entries().lock().unwrap();
        map.remove(&a.host);
        map.remove(&b.host);
    }
    #[tokio::test]
    #[ignore = "requires an explicitly configured public Cloudflare SSH test hostname; no credentials are used"]
    async fn live_public_ssh_banner() {
        let _ = auth::tls_provider().install_default();
        let host = std::env::var("POCKETXTERM_CF_TEST_HOST").expect("set POCKETXTERM_CF_TEST_HOST");
        super::validate_hostname(&host).unwrap();
        println!("{}", super::ws::connect_public_probe(&host).await.unwrap());
    }
    /// Interactive: opens the desktop browser and waits for the tester to sign
    /// in. The token stays in memory; only the SSH banner check is printed.
    #[tokio::test]
    #[ignore = "interactive Access sign-in in the desktop browser"]
    async fn live_access_login_and_ssh_banner() {
        use futures_util::StreamExt;
        let _ = auth::tls_provider().install_default();
        let host =
            std::env::var("POCKETXTERM_CF_ACCESS_HOST").expect("set POCKETXTERM_CF_ACCESS_HOST");
        let info = auth::discover(&host).await.unwrap();
        println!("discovered Access application on {}", info.auth_domain);
        let exchange = auth::Exchange::new(&info).unwrap();
        super::open_browser(exchange.browser_url.as_str())
            .await
            .unwrap();
        println!("browser opened; waiting for sign-in");
        let token = exchange
            .receive(&info, CancellationToken::new())
            .await
            .unwrap();
        println!("app token received and verified");
        let mut socket = match super::ws::open(&info.host, Some(&token.jwt)).await {
            Ok(socket) => socket,
            Err(super::ws::OpenError::LoginRequired) => {
                panic!("Access still requires login with the verified token")
            }
            Err(super::ws::OpenError::Failure(e)) => panic!("tunnel failed: {e}"),
        };
        let first = tokio::time::timeout(Duration::from_secs(10), socket.next())
            .await
            .unwrap();
        match first {
            Some(Ok(tokio_tungstenite::tungstenite::Message::Binary(b))) => {
                assert!(b.starts_with(b"SSH-2.0-"), "unexpected first bytes");
                println!("SSH banner received through Access-protected tunnel");
            }
            other => panic!(
                "unexpected first message: {:?}",
                other.map(|m| m.map(|m| m.len()))
            ),
        }
    }
}
