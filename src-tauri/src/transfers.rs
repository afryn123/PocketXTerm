//! Uploads are independent SSH connections. No file bytes or saved secrets enter JS.
use crate::sync::LockExt;
use crate::{
    error::{AppError, AppResult},
    ssh::{
        client::{self, AuthMethod, HostKeyPrompt},
        events::EventSink,
        host_key::KnownHosts,
    },
    state::AppState,
    storage::SavedStore,
};
use russh_sftp::{
    client::{Config, SftpSession},
    protocol::{FileAttributes, OpenFlags},
};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::{
    collections::HashMap,
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use tauri::State;
use tokio::{io::AsyncWriteExt, sync::Semaphore};
use tokio_util::sync::CancellationToken;

/// Serialized in camelCase for the UI and the encrypted job records; the
/// names must not change or stored records stop decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferState {
    Queued,
    Connecting,
    Transferring,
    Cancelling,
    Completed,
    Cleaned,
    Cancelled,
    NeedsLogin,
    Interrupted,
    Failed,
}
impl TransferState {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Connecting | Self::Transferring | Self::Cancelling
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferSummary {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    pub state: TransferState,
    pub bytes_sent: u64,
    pub total_bytes: Option<u64>,
    pub files_done: u32,
    pub bytes_per_second: u64,
    pub destination: String,
    pub partial: Option<String>,
    pub message: Option<String>,
    #[serde(default)]
    pub finalized: bool,
}
impl TransferSummary {
    pub fn active(&self) -> bool {
        self.state.active()
    }
}
struct Job {
    summary: Mutex<TransferSummary>,
    cancel: CancellationToken,
    store: Arc<SavedStore>,
}
impl Job {
    fn phase(&self, value: &str) {
        self.update(|s| s.message = Some(value.into()));
    }
    fn update(&self, f: impl FnOnce(&mut TransferSummary)) {
        f(&mut self.summary.locked());
    }
    fn snapshot(&self) -> TransferSummary {
        self.summary.locked().clone()
    }
    /// Without copying the summary.
    fn is_active(&self) -> bool {
        self.summary.locked().active()
    }
    /// Marks a job that could not start as failed and records it.
    async fn fail(&self, error: &AppError) -> AppResult<()> {
        self.update(|s| {
            s.state = TransferState::Failed;
            s.finalized = true;
            s.message = Some(error.to_string());
        });
        self.persist().await
    }
    async fn persist(&self) -> AppResult<()> {
        let value = self.snapshot();
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            store.save_transfer(&value.id, &value, value.partial.is_some(), value.finalized)
        })
        .await
        .map_err(|_| AppError::Storage)?
    }
}
static JOBS: OnceLock<Mutex<HashMap<String, Arc<Job>>>> = OnceLock::new();
static LIMIT: OnceLock<Arc<Semaphore>> = OnceLock::new();
static PLATFORM_READY: AtomicBool = AtomicBool::new(!cfg!(target_os = "android"));
pub fn platform_ready(ready: bool) {
    PLATFORM_READY.store(ready, Ordering::Release);
}
static RESTORED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
static SUBMISSIONS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
fn jobs() -> &'static Mutex<HashMap<String, Arc<Job>>> {
    JOBS.get_or_init(Mutex::default)
}
pub fn summaries() -> Vec<TransferSummary> {
    jobs().locked().values().map(|j| j.snapshot()).collect()
}
pub fn active_count() -> usize {
    jobs().locked().values().filter(|j| j.is_active()).count()
}
pub fn cancel(id: &str) {
    if let Some(job) = jobs().locked().get(id) {
        if job.is_active() {
            job.update(|s| s.state = TransferState::Cancelling);
            job.cancel.cancel();
        }
    }
}
pub fn cancel_all() {
    for summary in summaries() {
        cancel(&summary.id);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferRequest {
    profile_id: String,
    selection_id: String,
    destination: String,
    auth: Option<AuthMethod>,
}

struct SourceItem {
    kind: String,
    relative: String,
    size: Option<u64>,
    file: Option<std::fs::File>,
}
static READ_LIMIT: OnceLock<Arc<Semaphore>> = OnceLock::new();
const READ_CHUNK: usize = 64 * 1024;

/// A selected file being streamed, with one buffer reused for every chunk.
struct SourceReader {
    file: std::fs::File,
    buffer: Vec<u8>,
}
impl SourceReader {
    fn new(file: std::fs::File) -> AppResult<Self> {
        #[cfg(target_os = "android")]
        {
            use std::os::fd::AsRawFd;
            let fd = file.as_raw_fd();
            // SAF may return a pipe. Nonblocking IO lets cancellation release
            // a stalled pipe rather than abandoning a blocked worker forever.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
            {
                return Err(AppError::InvalidInput(
                    "selected file cannot be streamed".into(),
                ));
            }
        }
        Ok(Self {
            file,
            buffer: vec![0u8; READ_CHUNK],
        })
    }
}

/// Reads the next chunk into `source.buffer`; returns how many bytes (0 at
/// the end). The reader travels into the blocking worker and back.
async fn read_source(
    mut source: SourceReader,
    token: &CancellationToken,
) -> AppResult<(SourceReader, usize)> {
    let reading = token.child_token();
    let _cancel_on_drop = reading.clone().drop_guard();
    let permit = READ_LIMIT
        .get_or_init(|| Arc::new(Semaphore::new(2)))
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| AppError::SessionClosed)?;
    tokio::task::spawn_blocking(move || {
        // Keep the permit AND descriptor inside the actual blocking read.
        // Cancelling the async waiter cannot create unbounded orphan IO tasks.
        let _permit = permit;
        let SourceReader { file, buffer } = &mut source;
        let count = loop {
            if reading.is_cancelled() {
                return Err(AppError::Cancelled);
            }
            #[cfg(target_os = "android")]
            {
                use std::os::fd::AsRawFd;
                let mut descriptor = libc::pollfd {
                    fd: file.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let ready = unsafe { libc::poll(&mut descriptor, 1, 100) };
                if ready == 0 {
                    continue;
                }
                if ready < 0 {
                    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(AppError::InvalidInput(
                        "selected file could not be read".into(),
                    ));
                }
            }
            match file.read(buffer) {
                Ok(count) => break count,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Err(_) => {
                    return Err(AppError::InvalidInput(
                        "selected file could not be read".into(),
                    ))
                }
            }
        };
        Ok((source, count))
    })
    .await
    .map_err(|_| AppError::SessionClosed)?
}
struct NativeSource {
    id: String,
    owner: String,
    released: AtomicBool,
}
/// Blocking call into FileSourcePlugin for one selection.
#[cfg(target_os = "android")]
fn files_call<T: serde::de::DeserializeOwned>(
    command: &str,
    id: &str,
    owner: &str,
) -> AppResult<T> {
    crate::mobile::FILES
        .get()
        .ok_or(AppError::Storage)?
        .run_mobile_plugin(command, serde_json::json!({"id": id, "owner": owner}))
        .map_err(|_| AppError::InvalidInput("selected file or folder is unavailable".into()))
}
impl NativeSource {
    async fn call<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        command: &'static str,
    ) -> AppResult<T> {
        #[cfg(target_os = "android")]
        {
            let id = self.id.clone();
            let owner = self.owner.clone();
            tokio::task::spawn_blocking(move || files_call(command, &id, &owner))
                .await
                .map_err(|_| AppError::Storage)?
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (&self.id, &self.owner, command);
            Err(AppError::InvalidInput(
                "Android file picker is required".into(),
            ))
        }
    }
    async fn next(&self) -> AppResult<SourceItem> {
        #[cfg(target_os = "android")]
        {
            use std::os::fd::FromRawFd;
            #[derive(Deserialize)]
            struct Response {
                kind: String,
                #[serde(default)]
                relative: String,
                size: Option<u64>,
                fd: Option<i32>,
            }
            let id = self.id.clone();
            let owner = self.owner.clone();
            tokio::task::spawn_blocking(move || {
                let item: Response = files_call("next", &id, &owner)?;
                // Adopt ownership inside the worker: cancellation may abandon its
                // JoinHandle, in which case dropping the result still closes the FD.
                let file = match item.fd {
                    Some(fd) if fd >= 0 => {
                        // FileSourcePlugin detached the descriptor in this same process.
                        Some(unsafe { std::fs::File::from_raw_fd(fd) })
                    }
                    _ => None,
                };
                Ok(SourceItem {
                    kind: item.kind,
                    relative: item.relative,
                    size: item.size,
                    file,
                })
            })
            .await
            .map_err(|_| AppError::Storage)?
        }
        #[cfg(not(target_os = "android"))]
        {
            Err(AppError::InvalidInput(
                "Android file picker is required".into(),
            ))
        }
    }
    async fn release(&self) {
        if !self.released.swap(true, Ordering::AcqRel) {
            let _ = tokio::time::timeout(
                Duration::from_secs(3),
                self.call::<serde_json::Value>("release"),
            )
            .await;
        }
    }
}
impl Drop for NativeSource {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        if !self.released.swap(true, Ordering::AcqRel) {
            let id = self.id.clone();
            let owner = self.owner.clone();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn_blocking(move || {
                    let _ = files_call::<serde_json::Value>("release", &id, &owner);
                });
            }
        }
    }
}

async fn restore(store: Arc<SavedStore>) -> AppResult<()> {
    RESTORED.get_or_try_init(|| async {
        let copy = store.clone();
        let loaded = tokio::task::spawn_blocking(move || copy.load_transfers::<TransferSummary>()).await.map_err(|_| AppError::Storage)??;
        let mut restored = Vec::new();
        {
            let mut map = jobs().locked();
            for mut summary in loaded {
                if summary.active() { summary.state = TransferState::Interrupted; summary.message = Some("The previous process stopped. Completed files were kept; check any pending temporary file.".into()); }
                summary.finalized = true;
                let job = Arc::new(Job { summary: Mutex::new(summary.clone()), cancel: CancellationToken::new(), store: store.clone() });
                map.entry(summary.id).or_insert_with(|| job.clone()); restored.push(job);
            }
        }
        for job in restored { job.persist().await?; }
        Ok::<(), AppError>(())
    }).await?;
    Ok(())
}

#[tauri::command]
pub async fn transfer_list(store: State<'_, Arc<SavedStore>>) -> AppResult<Vec<TransferSummary>> {
    restore(Arc::clone(&store)).await?;
    Ok(summaries())
}
#[tauri::command]
pub fn transfer_cancel(id: String) {
    cancel(&id);
}

#[tauri::command]
pub async fn transfer_forget(id: String) -> AppResult<()> {
    let job = {
        let mut map = jobs().locked();
        let job = map.get(&id).ok_or(AppError::SessionNotFound)?;
        let snapshot = job.snapshot();
        if snapshot.active() || !snapshot.finalized || snapshot.partial.is_some() {
            return Err(AppError::InvalidInput(
                "finish transfer cleanup before removing its history".into(),
            ));
        }
        map.remove(&id).ok_or(AppError::SessionNotFound)?
    };
    let store = job.store.clone();
    tokio::task::spawn_blocking(move || store.delete_transfer(&id))
        .await
        .map_err(|_| AppError::Storage)?
}

#[tauri::command]
pub async fn transfer_cleanup(
    state: State<'_, AppState>,
    id: String,
    auth: Option<AuthMethod>,
) -> AppResult<()> {
    let _submission = SUBMISSIONS.lock().await;
    let job = {
        let mut map = jobs().locked();
        if map.values().filter(|j| j.is_active()).count() >= 8 {
            return Err(AppError::InvalidInput("transfer queue is full".into()));
        }
        let old = map.get(&id).ok_or(AppError::SessionNotFound)?;
        let mut snapshot = old.snapshot();
        if snapshot.active() || !snapshot.finalized {
            return Err(AppError::InvalidInput(
                "transfer cleanup is still running".into(),
            ));
        }
        let partial = snapshot.partial.as_ref().ok_or(AppError::InvalidInput(
            "no temporary file needs cleanup".into(),
        ))?;
        if !partial.ends_with(&format!("/.pocketxterm-{id}.part")) {
            return Err(AppError::InvalidInput(
                "temporary file identity is invalid".into(),
            ));
        }
        snapshot.state = TransferState::Queued;
        snapshot.finalized = false;
        let job = Arc::new(Job {
            summary: Mutex::new(snapshot),
            cancel: CancellationToken::new(),
            store: old.store.clone(),
        });
        map.insert(id, job.clone());
        job
    };
    if let Err(error) = crate::background::transfer_started() {
        job.fail(&error).await?;
        return Err(error);
    }
    let summary = job.snapshot();
    let request = TransferRequest {
        profile_id: summary.profile_id,
        selection_id: String::new(),
        destination: summary.destination,
        auth,
    };
    let hosts = state.known_hosts.clone();
    tokio::spawn(async move {
        execute(job, None, request, hosts, true).await;
    });
    Ok(())
}

#[tauri::command]
pub async fn transfer_start(
    store: State<'_, Arc<SavedStore>>,
    state: State<'_, AppState>,
    request: TransferRequest,
) -> AppResult<String> {
    let _submission = SUBMISSIONS.lock().await;
    if request.destination.is_empty()
        || request.destination.len() > 4096
        || request.destination.chars().any(char::is_control)
    {
        return Err(AppError::InvalidInput("destination is not valid".into()));
    }
    restore(Arc::clone(&store)).await?;
    if active_count() >= 8 {
        return Err(AppError::InvalidInput(
            "transfer queue is full (maximum 8)".into(),
        ));
    }
    let history = summaries();
    if history.len() >= 50 && history.iter().all(|s| s.active() || s.partial.is_some()) {
        return Err(AppError::InvalidInput(
            "clean pending temporary files before adding more transfers".into(),
        ));
    }
    let source = NativeSource {
        id: request.selection_id.clone(),
        owner: uuid::Uuid::new_v4().to_string(),
        released: AtomicBool::new(false),
    };
    #[derive(Deserialize)]
    struct Info {
        name: String,
        size: Option<u64>,
    }
    let info: Info = source.call("claim").await?;
    let id = uuid::Uuid::new_v4().to_string();
    let job = Arc::new(Job {
        summary: Mutex::new(TransferSummary {
            id: id.clone(),
            profile_id: request.profile_id.clone(),
            name: info.name,
            state: TransferState::Queued,
            bytes_sent: 0,
            total_bytes: info.size,
            files_done: 0,
            bytes_per_second: 0,
            destination: request.destination.clone(),
            partial: None,
            message: None,
            finalized: false,
        }),
        cancel: CancellationToken::new(),
        store: Arc::clone(&store),
    });
    job.persist().await?;
    {
        let mut map = jobs().locked();
        if map.values().filter(|j| j.is_active()).count() >= 8 {
            return Err(AppError::InvalidInput("transfer queue is full".into()));
        }
        // Keep bounded recent history in memory; encrypted disk records are retained
        // if a remote partial needs cleanup.
        while map.len() >= 50 {
            let old = map
                .iter()
                .find(|(_, j)| {
                    let s = j.summary.locked();
                    !s.active() && s.partial.is_none()
                })
                .map(|(id, _)| id.clone());
            if let Some(old) = old {
                map.remove(&old);
            } else {
                break;
            }
        }
        map.insert(id.clone(), job.clone());
    }
    if let Err(error) = crate::background::transfer_started() {
        job.fail(&error).await?;
        source.release().await;
        return Err(error);
    }
    let known_hosts = state.known_hosts.clone();
    tokio::spawn(async move {
        execute(job, Some(source), request, known_hosts, false).await;
    });
    Ok(id)
}

async fn step<T, E>(
    token: &CancellationToken,
    future: impl Future<Output = Result<T, E>>,
) -> AppResult<T> {
    tokio::select! {
        biased;
        _ = token.cancelled() => Err(AppError::Cancelled),
        result = tokio::time::timeout(Duration::from_secs(30), future) => match result { Ok(Ok(value)) => Ok(value), Ok(Err(_)) => Err(AppError::Ssh("file transfer operation failed".into())), Err(_) => Err(AppError::Timeout) }
    }
}

async fn app_step<T>(
    token: &CancellationToken,
    future: impl Future<Output = AppResult<T>>,
) -> AppResult<T> {
    // AppError already contains a sanitized user-facing explanation.
    step(token, async { Ok::<_, ()>(future.await) }).await?
}

fn relative_path(value: &str) -> AppResult<()> {
    if value.is_empty()
        || value.len() > 4096
        || value.split('/').any(|p| {
            p.is_empty()
                || p == "."
                || p == ".."
                || p.contains('\\')
                || p.chars().any(char::is_control)
        })
    {
        return Err(AppError::InvalidInput(
            "unsafe file name in selection".into(),
        ));
    }
    Ok(())
}

async fn execute(
    job: Arc<Job>,
    source: Option<NativeSource>,
    request: TransferRequest,
    known_hosts: Arc<KnownHosts>,
    cleanup: bool,
) {
    let semaphore = LIMIT.get_or_init(|| Arc::new(Semaphore::new(2))).clone();
    let mut ssh = None;
    let mut sftp = None;
    let connection_prompt = Arc::new(HostKeyPrompt::default());
    let _connection_cleanup = connection_prompt.cleanup();
    let result = async {
        let _permit = tokio::select! { biased; _ = job.cancel.cancelled() => return Err(AppError::Cancelled), permit = semaphore.acquire_owned() => permit.map_err(|_| AppError::SessionClosed)? };
        // The OS job/service must own the work before any network IO starts.
        let waiting = Instant::now();
        while !PLATFORM_READY.load(Ordering::Acquire) {
            tokio::select! { biased; _ = job.cancel.cancelled() => return Err(AppError::Cancelled), _ = tokio::time::sleep(Duration::from_millis(100)) => {} }
            if waiting.elapsed() > Duration::from_secs(120) { return Err(AppError::Timeout); }
        }
        job.update(|s| s.state = TransferState::Connecting); job.persist().await?;
        job.phase("Loading saved connection");
        let store = job.store.clone();
        let params = tokio::task::spawn_blocking(move || store.connect_params(&request.profile_id, request.auth, 80, 24)).await.map_err(|_| AppError::Storage)??;
        let host = crate::transport::trust_host(params.transport, &params.host); let port = params.port; let known = known_hosts.clone();
        if tokio::task::spawn_blocking(move || known.get(&host, port)).await.map_err(|_| AppError::Storage)??.is_none() {
            return Err(AppError::HostKeyRejected("connect to this saved session once to verify its host key before transferring".into()));
        }
        job.phase("Authenticating SFTP connection");
        let handle = app_step(&job.cancel, client::connect_and_authenticate(&params, known_hosts, connection_prompt.clone(), EventSink::new(|_| {}), false)).await?;
        drop(params.auth);
        ssh = Some(handle);
        job.phase("Opening SFTP subsystem");
        let channel = step(&job.cancel, ssh.as_ref().ok_or(AppError::SessionClosed)?.channel_open_session()).await?;
        step(&job.cancel, channel.request_subsystem(true, "sftp")).await?;
        let config = Config { max_concurrent_reads: 1, max_concurrent_writes: 2, request_timeout_secs: 15, ..Default::default() };
        sftp = Some(step(&job.cancel, SftpSession::new_with_config(channel.into_stream(), config)).await?);
        let connection = sftp.as_ref().ok_or(AppError::SessionClosed)?;
        if cleanup {
            let partial = job.snapshot().partial.ok_or(AppError::SessionClosed)?;
            if step(&job.cancel, connection.try_exists(partial.as_str())).await? { step(&job.cancel, connection.remove_file(partial.as_str())).await?; }
            job.update(|s| s.partial = None);
            return Ok(());
        }
        job.phase("Checking destination folder");
        let base = step(&job.cancel, connection.canonicalize(request.destination.as_str())).await?.to_string();
        let metadata = step(&job.cancel, connection.metadata(base.as_str())).await?;
        if !metadata.is_dir() { return Err(AppError::InvalidInput("destination must be an existing directory".into())); }
        job.update(|s| s.state = TransferState::Transferring); job.persist().await?;
        let started = Instant::now(); let mut last_saved = Instant::now();
        loop {
            job.phase("Reading selected content");
            let mut item = app_step(&job.cancel, source.as_ref().ok_or(AppError::SessionClosed)?.next()).await?;
            if item.kind == "end" { break; }
            relative_path(&item.relative)?;
            let target = format!("{}/{}", base.trim_end_matches('/'), item.relative);
            if item.kind == "directory" {
                job.phase("Creating destination folder");
                if step(&job.cancel, connection.try_exists(target.as_str())).await? {
                    let attrs = step(&job.cancel, connection.symlink_metadata(target.as_str())).await?;
                    if !attrs.is_dir() || attrs.is_symlink() { return Err(AppError::InvalidInput("destination contains a symlink or conflicting file".into())); }
                } else { step(&job.cancel, connection.create_dir(target.as_str())).await?; }
                continue;
            }
            job.phase("Checking destination file");
            if step(&job.cancel, connection.try_exists(target.as_str())).await? { return Err(AppError::InvalidInput("a destination file already exists; choose another folder".into())); }
            let parent = target.rsplit_once('/').map(|(p,_)| p).unwrap_or(&base);
            let partial = format!("{parent}/.pocketxterm-{}.part", job.snapshot().id);
            job.update(|s| s.partial = Some(partial.clone())); job.persist().await?;
            let attrs = FileAttributes { permissions: Some(0o100600), ..Default::default() };
            job.phase("Opening temporary destination file");
            let mut remote = step(&job.cancel, connection.open_with_flags_and_attributes(partial.as_str(), OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE, attrs)).await?;
            job.phase("Streaming selected file");
            let mut input = Some(SourceReader::new(item.file.take().ok_or(AppError::InvalidInput("file could not be opened".into()))?)?);
            let mut file_bytes = 0u64;
            loop {
                let (source, read) = app_step(&job.cancel, read_source(input.take().ok_or(AppError::SessionClosed)?, &job.cancel)).await?;
                if read == 0 { break; }
                step(&job.cancel, remote.write_all(&source.buffer[..read])).await?;
                input = Some(source);
                // Await acknowledgement before reporting bytes as transferred.
                step(&job.cancel, remote.flush()).await?;
                file_bytes += read as u64;
                job.update(|s| { s.bytes_sent += read as u64; s.bytes_per_second = (s.bytes_sent as f64 / started.elapsed().as_secs_f64().max(0.001)) as u64; });
                if last_saved.elapsed() >= Duration::from_secs(1) { job.persist().await?; last_saved = Instant::now(); }
            }
            step(&job.cancel, remote.close()).await?;
            if item.size.is_some_and(|expected| expected != file_bytes) { return Err(AppError::InvalidInput("source changed during transfer; the destination was not committed".into())); }
            job.phase("Committing completed file");
            step(&job.cancel, connection.rename(partial.as_str(), target.as_str())).await?;
            job.update(|s| { s.partial = None; s.files_done += 1; }); job.persist().await?;
        }
        Ok(())
    }.await;
    // Cleanup is bounded and intentionally not cancelled by the same token.
    if let (Some(connection), Some(partial)) = (&sftp, job.snapshot().partial) {
        if matches!(
            tokio::time::timeout(
                Duration::from_secs(3),
                connection.remove_file(partial.as_str())
            )
            .await,
            Ok(Ok(()))
        ) {
            job.update(|s| s.partial = None);
        }
    }
    if let Some(connection) = sftp {
        let _ = tokio::time::timeout(Duration::from_secs(2), connection.close()).await;
    }
    if let Some(handle) = ssh {
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            handle.disconnect(russh::Disconnect::ByApplication, "", "en"),
        )
        .await;
    }
    if let Some(source) = source {
        source.release().await;
    }
    job.update(|s| {
        s.bytes_per_second = 0;
        match result {
            Ok(()) if cleanup => {
                s.state = TransferState::Cleaned;
                s.message =
                    Some("Temporary remote file removed. Completed files were kept.".into());
            }
            Ok(()) => {
                s.state = TransferState::Completed;
                s.total_bytes = Some(s.bytes_sent);
                s.message = None;
            }
            Err(AppError::Cancelled) => {
                s.state = TransferState::Cancelled;
                s.message = Some("Transfer cancelled. Completed files were kept.".into());
            }
            Err(AppError::CloudflareLoginRequired) => {
                s.state = TransferState::NeedsLogin;
                s.message = Some("Cloudflare sign-in required. Open the app to sign in, then choose the source again to retry this upload.".into());
            }
            Err(error) => {
                s.state = TransferState::Failed;
                s.message = Some(format!(
                    "{}: {error}",
                    s.message.take().unwrap_or_else(|| "Transfer".into())
                ));
            }
        }
    });
    let _ = job.persist().await;
    job.update(|s| s.finalized = true);
    let _ = job.persist().await;
    if job.snapshot().state == TransferState::NeedsLogin {
        crate::cloudflare::notify_login_required().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn state_names_stay_compatible_with_stored_records_and_the_ui() {
        use TransferState::*;
        for (state, name) in [
            (Queued, "queued"),
            (Connecting, "connecting"),
            (Transferring, "transferring"),
            (Cancelling, "cancelling"),
            (Completed, "completed"),
            (Cleaned, "cleaned"),
            (Cancelled, "cancelled"),
            (NeedsLogin, "needsLogin"),
            (Interrupted, "interrupted"),
            (Failed, "failed"),
        ] {
            let text = serde_json::to_string(&state).unwrap();
            assert_eq!(text, format!("\"{name}\""));
            assert_eq!(serde_json::from_str::<TransferState>(&text).unwrap(), state);
        }
    }
    #[test]
    fn rejects_traversal_and_control_characters() {
        for path in [
            "../secret",
            "a/../b",
            "/etc/passwd",
            "a//b",
            "a\\b",
            "a\0b",
            ".",
            "",
        ] {
            assert!(relative_path(path).is_err(), "{path:?}");
        }
        assert!(relative_path("folder/sub/file.txt").is_ok());
    }
    #[tokio::test]
    async fn streams_a_file_in_chunks_through_one_buffer() {
        let data: Vec<u8> = (0..READ_CHUNK * 2 + 123).map(|i| i as u8).collect();
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, &data).unwrap();
        std::io::Seek::rewind(&mut file).unwrap();
        let token = CancellationToken::new();
        let mut source = SourceReader::new(file).unwrap();
        let buffer = source.buffer.as_ptr();
        let mut read_back = Vec::new();
        loop {
            let (next, read) = read_source(source, &token).await.unwrap();
            assert_eq!(next.buffer.as_ptr(), buffer, "the buffer is reused");
            if read == 0 {
                break;
            }
            read_back.extend_from_slice(&next.buffer[..read]);
            source = next;
        }
        assert_eq!(read_back, data);
    }
    #[tokio::test]
    async fn cancellation_interrupts_an_unresponsive_operation() {
        let token = CancellationToken::new();
        token.cancel();
        let result = step::<(), ()>(&token, std::future::pending()).await;
        assert!(matches!(result, Err(AppError::Cancelled)));
    }
}
