//! Central registry of live SSH sessions. Each session is owned by one task;
//! the manager only keeps the handles needed to talk to that task.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tokio::sync::mpsc;

use crate::error::{AppError, AppResult};
use crate::ssh::client::{self, ConnectParams, HostKeyPrompt};
use crate::ssh::events::{EventSink, SessionEvent};
use crate::ssh::host_key::KnownHosts;
use crate::ssh::terminal::{self, FlowControl, PumpExit, SessionInput};

const INPUT_QUEUE: usize = 512;
const DEFAULT_TERM: &str = "xterm-256color";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
// `Disconnected` and `Reconnecting` are part of the UI contract; manual
// reconnect (Phase 1) is the first producer.
#[allow(dead_code)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    AwaitingHostVerification,
    AwaitingAuthentication,
    Connected,
    Reconnecting,
    Failed,
    Closed,
}

struct SessionHandle {
    input: mpsc::Sender<SessionInput>,
    flow: Arc<FlowControl>,
    prompt: Arc<HostKeyPrompt>,
}

#[derive(Default)]
pub struct SessionManager {
    sessions: Mutex<HashMap<String, SessionHandle>>,
}

impl SessionManager {
    fn with<T>(&self, id: &str, f: impl FnOnce(&SessionHandle) -> T) -> AppResult<T> {
        let sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        sessions.get(id).map(f).ok_or(AppError::SessionNotFound)
    }

    fn remove(&self, id: &str) {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
    }

    pub fn count(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    /// Registers a session and spawns its task. Returns the session id at
    /// once; progress is reported through `events`.
    pub fn open(
        self: &Arc<Self>,
        params: ConnectParams,
        known_hosts: Arc<KnownHosts>,
        events: EventSink,
        output: impl FnMut(Vec<u8>) + Send + 'static,
    ) -> AppResult<String> {
        params.validate()?;
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = mpsc::channel(INPUT_QUEUE);
        let flow = Arc::new(FlowControl::default());
        let prompt = Arc::new(HostKeyPrompt::default());
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                id.clone(),
                SessionHandle {
                    input: tx,
                    flow: flow.clone(),
                    prompt: prompt.clone(),
                },
            );

        let manager = Arc::clone(self);
        let task_id = id.clone();
        tauri::async_runtime::spawn(async move {
            let result = run_session(
                params,
                known_hosts,
                prompt,
                flow,
                rx,
                events.clone(),
                output,
            )
            .await;
            manager.remove(&task_id);
            match result {
                Ok(PumpExit::Remote { exit_status }) => {
                    events.send(SessionEvent::Exit { exit_status });
                    events.state(
                        ConnectionState::Closed,
                        Some("the remote shell closed the session".into()),
                    );
                }
                Ok(PumpExit::Local) => events.state(ConnectionState::Closed, None),
                Err(e) => {
                    tracing::info!("session ended with an error");
                    events.state(ConnectionState::Failed, Some(e.to_string()));
                }
            }
        });
        Ok(id)
    }

    pub fn send_input(&self, id: &str, input: SessionInput) -> AppResult<()> {
        let tx = self.with(id, |s| s.input.clone())?;
        tx.try_send(input).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => AppError::Backpressure,
            mpsc::error::TrySendError::Closed(_) => AppError::SessionClosed,
        })
    }

    pub fn ack(&self, id: &str, bytes: usize) -> AppResult<()> {
        self.with(id, |s| s.flow.ack(bytes))
    }

    pub fn respond_host_key(&self, id: &str, accept: bool) -> AppResult<()> {
        if self.with(id, |s| s.prompt.respond(accept))? {
            Ok(())
        } else {
            Err(AppError::InvalidInput(
                "no host key confirmation is pending".into(),
            ))
        }
    }

    pub fn close(&self, id: &str) -> AppResult<()> {
        // `send` would block if the queue is full; closing must always work,
        // so fall back to dropping the handle, which also ends the task.
        let tx = self.with(id, |s| s.input.clone())?;
        if tx.try_send(SessionInput::Close).is_err() {
            self.remove(id);
        }
        Ok(())
    }
}

async fn run_session(
    params: ConnectParams,
    known_hosts: Arc<KnownHosts>,
    prompt: Arc<HostKeyPrompt>,
    flow: Arc<FlowControl>,
    mut input: mpsc::Receiver<SessionInput>,
    events: EventSink,
    output: impl FnMut(Vec<u8>),
) -> AppResult<PumpExit> {
    events.state(ConnectionState::Connecting, None);

    // Connect, but stay responsive to Close and remember the latest size.
    // The size lives outside `params`, which the connect future borrows.
    let (mut cols, mut rows) = (params.cols, params.rows);
    let handle = {
        let connecting =
            client::connect_and_authenticate(&params, known_hosts, prompt, events.clone());
        tokio::pin!(connecting);
        loop {
            tokio::select! {
                res = &mut connecting => break res?,
                cmd = input.recv() => match cmd {
                    Some(SessionInput::Resize { cols: c, rows: r }) => { cols = c; rows = r; }
                    // Keystrokes before the shell exists are discarded on purpose.
                    Some(SessionInput::Data(_)) => {}
                    Some(SessionInput::Close) | None => return Ok(PumpExit::Local),
                },
            }
        }
    };
    // AuthMethod::drop erases credential strings after authentication, rather
    // than keeping them alive for the entire interactive shell session.
    drop(params.auth);

    let term = params.term.as_deref().unwrap_or(DEFAULT_TERM);
    let channel = terminal::open_shell(&handle, term, cols, rows).await?;
    events.state(ConnectionState::Connected, None);
    tracing::info!("interactive shell opened");

    let exit = terminal::pump(channel, input, flow, output).await;
    let _ = handle
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;
    exit
}
