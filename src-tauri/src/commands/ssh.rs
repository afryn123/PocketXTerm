use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::State;

use crate::error::{AppError, AppResult};
use crate::ssh::client::ConnectParams;
use crate::ssh::events::{EventSink, SessionEvent};
use crate::ssh::terminal::SessionInput;
use crate::state::AppState;

/// Largest single write accepted from the UI (a big paste).
const MAX_WRITE: usize = 64 * 1024;

#[tauri::command]
pub fn ssh_connect(
    state: State<'_, AppState>,
    params: ConnectParams,
    events: Channel<SessionEvent>,
    output: Channel<InvokeResponseBody>,
) -> AppResult<String> {
    open_session(&state, params, events, output)
}

pub(crate) fn open_session(
    state: &AppState,
    params: ConnectParams,
    events: Channel<SessionEvent>,
    output: Channel<InvokeResponseBody>,
) -> AppResult<String> {
    crate::background::work_started()?;
    tracing::info!(port = params.port, "ssh_connect");
    let sink = EventSink::new(move |e| {
        let _ = events.send(e);
    });
    state
        .sessions
        .open(params, state.known_hosts.clone(), sink, move |bytes| {
            // Raw bytes arrive in JS as an ArrayBuffer: no base64/JSON overhead.
            output.send(InvokeResponseBody::Raw(bytes)).is_ok()
        })
}

#[tauri::command]
pub fn session_list(state: State<'_, AppState>) -> Vec<crate::sessions::SessionSummary> {
    state.sessions.summaries()
}

#[tauri::command]
pub fn session_attach(
    state: State<'_, AppState>,
    session_id: String,
    events: Channel<SessionEvent>,
    output: Channel<InvokeResponseBody>,
) -> AppResult<()> {
    state.sessions.attach(
        &session_id,
        EventSink::new(move |e| {
            let _ = events.send(e);
        }),
        move |bytes| output.send(InvokeResponseBody::Raw(bytes)).is_ok(),
    )
}

#[tauri::command]
pub fn ssh_write(state: State<'_, AppState>, session_id: String, data: Vec<u8>) -> AppResult<()> {
    if data.len() > MAX_WRITE {
        return Err(AppError::InvalidInput("input is too large".into()));
    }
    if data.is_empty() {
        return Ok(());
    }
    state
        .sessions
        .send_input(&session_id, SessionInput::Data(data))
}

#[tauri::command]
pub fn ssh_resize(
    state: State<'_, AppState>,
    session_id: String,
    cols: u32,
    rows: u32,
) -> AppResult<()> {
    if !(1..=1000).contains(&cols) || !(1..=1000).contains(&rows) {
        return Err(AppError::InvalidInput(
            "terminal size is out of range".into(),
        ));
    }
    state
        .sessions
        .send_input(&session_id, SessionInput::Resize { cols, rows })
}

#[tauri::command]
pub fn ssh_ack(state: State<'_, AppState>, session_id: String, bytes: usize) -> AppResult<()> {
    state.sessions.ack(&session_id, bytes)
}

#[tauri::command]
pub fn ssh_host_key_respond(
    state: State<'_, AppState>,
    session_id: String,
    accept: bool,
) -> AppResult<()> {
    state.sessions.respond_host_key(&session_id, accept)
}

#[tauri::command]
pub fn ssh_disconnect(state: State<'_, AppState>, session_id: String) -> AppResult<()> {
    state.sessions.close(&session_id)
}

#[tauri::command]
pub fn ssh_session_count(state: State<'_, AppState>) -> usize {
    state.sessions.count()
}
