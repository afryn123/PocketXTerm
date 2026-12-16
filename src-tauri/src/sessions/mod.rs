//! Central registry of live SSH sessions. Each session is owned by one task;
//! the manager only keeps the handles needed to talk to that task.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::ssh::client::{self, ConnectParams, HostKeyPrompt};
use crate::ssh::events::{EventSink, SessionEvent};
use crate::ssh::host_key::KnownHosts;
use crate::ssh::terminal::{self, FlowControl, PumpExit, SessionInput};

const INPUT_QUEUE: usize = 32;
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

type OutputSink = Arc<dyn Fn(Vec<u8>) -> bool + Send + Sync>;
const HISTORY_BYTES: usize = 256 * 1024;
const MAX_SESSIONS: usize = 8;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub id: String,
    pub host: String,
    pub port: u16,
    pub username: String,
}

struct UiState {
    history: VecDeque<u8>,
    attached: Option<(EventSink, OutputSink)>,
    state: SessionEvent,
    prompt: Option<SessionEvent>,
}

struct SessionIo {
    ui: Mutex<UiState>,
    flow: Arc<FlowControl>,
}

impl SessionIo {
    fn output(&self, bytes: Vec<u8>) {
        let mut ui = self.ui.lock().unwrap_or_else(|p| p.into_inner());
        ui.history.extend(bytes.iter().copied());
        let extra = ui.history.len().saturating_sub(HISTORY_BYTES);
        ui.history.drain(..extra);
        if !ui.attached.as_ref().is_some_and(|(_, send)| send(bytes)) {
            ui.attached = None;
            self.flow.reset();
        }
    }

    fn event(&self, event: SessionEvent) {
        let mut ui = self.ui.lock().unwrap_or_else(|p| p.into_inner());
        // A cancelled SSH handshake can finish its callback after its owner
        // has closed. Never let that callback reopen a finished UI session.
        if matches!(
            &ui.state,
            SessionEvent::State {
                state: ConnectionState::Closed | ConnectionState::Failed,
                ..
            }
        ) {
            return;
        }
        match &event {
            SessionEvent::State { state, .. } => {
                ui.state = event.clone();
                if matches!(
                    state,
                    ConnectionState::Connected | ConnectionState::Closed | ConnectionState::Failed
                ) {
                    ui.prompt = None;
                }
            }
            SessionEvent::HostKeyUnknown { .. } | SessionEvent::HostKeyMismatch { .. } => {
                ui.prompt = Some(event.clone())
            }
            _ => {}
        }
        if let Some((sink, _)) = &ui.attached {
            sink.send(event);
        }
    }

    fn detach(&self) {
        self.ui.lock().unwrap_or_else(|p| p.into_inner()).attached = None;
        self.flow.reset();
    }

    fn attach(&self, events: EventSink, output: OutputSink) {
        let mut ui = self.ui.lock().unwrap_or_else(|p| p.into_inner());
        self.flow.reset();
        events.send(ui.state.clone());
        if let Some(prompt) = &ui.prompt {
            events.send(prompt.clone());
        }
        let history: Vec<u8> = ui.history.iter().copied().collect();
        self.flow.sent(history.len());
        if output(history) {
            ui.attached = Some((events, output));
        } else {
            self.flow.reset();
            ui.attached = None;
        }
    }
}

struct SessionHandle {
    cancel: CancellationToken,
    input: mpsc::Sender<SessionInput>,
    flow: Arc<FlowControl>,
    prompt: Arc<HostKeyPrompt>,
    io: Arc<SessionIo>,
    summary: SessionSummary,
}

#[derive(Default)]
pub struct SessionManager {
    sessions: Mutex<HashMap<String, SessionHandle>>,
}

struct SessionCleanup(Arc<SessionManager>, String, Arc<HostKeyPrompt>);
impl Drop for SessionCleanup {
    fn drop(&mut self) {
        self.2.cancel();
        self.0.remove(&self.1);
    }
}

impl SessionManager {
    pub fn summaries(&self) -> Vec<SessionSummary> {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .map(|s| s.summary.clone())
            .collect()
    }

    pub fn detach_all(&self) {
        for session in self
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
        {
            session.io.detach();
        }
    }

    pub fn attach(
        &self,
        id: &str,
        events: EventSink,
        output: impl Fn(Vec<u8>) -> bool + Send + Sync + 'static,
    ) -> AppResult<()> {
        self.with(id, |s| s.io.attach(events, Arc::new(output)))
    }

    pub fn close_all(&self) {
        let ids: Vec<_> = self.summaries().into_iter().map(|s| s.id).collect();
        for id in ids {
            let _ = self.close(&id);
        }
    }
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
        output: impl Fn(Vec<u8>) -> bool + Send + Sync + 'static,
    ) -> AppResult<String> {
        params.validate()?;
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = mpsc::channel(INPUT_QUEUE);
        let flow = Arc::new(FlowControl::default());
        let prompt = Arc::new(HostKeyPrompt::default());
        let cancel = CancellationToken::new();
        let io = Arc::new(SessionIo {
            flow: flow.clone(),
            ui: Mutex::new(UiState {
                history: VecDeque::new(),
                attached: Some((events, Arc::new(output))),
                state: SessionEvent::State {
                    state: ConnectionState::Connecting,
                    message: None,
                },
                prompt: None,
            }),
        });
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if sessions.len() >= MAX_SESSIONS {
            return Err(AppError::InvalidInput(
                "close a session before opening another (maximum 8)".into(),
            ));
        }
        sessions.insert(
            id.clone(),
            SessionHandle {
                cancel: cancel.clone(),
                input: tx,
                flow: flow.clone(),
                prompt: prompt.clone(),
                io: io.clone(),
                summary: SessionSummary {
                    id: id.clone(),
                    host: params.host.clone(),
                    port: params.port,
                    username: params.username.clone(),
                },
            },
        );
        drop(sessions);
        let event_io = io.clone();
        let events = EventSink::new(move |event| event_io.event(event));

        let manager = Arc::clone(self);
        let task_id = id.clone();
        tauri::async_runtime::spawn(async move {
            let cleanup = SessionCleanup(manager, task_id, prompt.clone());
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => Ok(PumpExit::Local),
                result = run_session(
                params,
                known_hosts,
                prompt,
                flow,
                rx,
                events.clone(),
                move |bytes| io.output(bytes),
                ) => result,
            };
            drop(cleanup);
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
        // Cancellation also interrupts a blocked network write, without waiting
        // for an input queue slot. The task owns final registry removal.
        self.with(id, |s| {
            s.prompt.cancel();
            let _ = s.input.try_send(SessionInput::Close);
            s.cancel.cancel();
        })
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
            client::connect_and_authenticate(&params, known_hosts, prompt, events.clone(), true);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_handshake_cannot_reopen_finished_session() {
        for state in [ConnectionState::Closed, ConnectionState::Failed] {
            let io = SessionIo {
                flow: Arc::new(FlowControl::default()),
                ui: Mutex::new(UiState {
                    history: VecDeque::new(),
                    attached: Some((
                        EventSink::new(|_| panic!("late event escaped")),
                        Arc::new(|_| true),
                    )),
                    state: SessionEvent::State {
                        state,
                        message: None,
                    },
                    prompt: None,
                }),
            };
            io.event(SessionEvent::State {
                state: ConnectionState::Connecting,
                message: None,
            });
            assert!(
                matches!(&io.ui.lock().unwrap().state, SessionEvent::State { state: actual, .. } if *actual == state)
            );
        }
    }
}
