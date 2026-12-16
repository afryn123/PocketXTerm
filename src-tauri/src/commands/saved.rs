use crate::{
    error::{AppError, AppResult},
    ssh::{client::AuthMethod, events::SessionEvent},
    state::AppState,
    storage::{SaveConnection, SavedConnection, SavedStore, UpdateConnection},
};
use std::sync::Arc;
use tauri::{
    ipc::{Channel, InvokeResponseBody},
    State,
};

#[tauri::command]
pub async fn saved_list(store: State<'_, Arc<SavedStore>>) -> AppResult<Vec<SavedConnection>> {
    let store = Arc::clone(&store);
    tauri::async_runtime::spawn_blocking(move || store.list())
        .await
        .map_err(|_| AppError::Storage)?
}

#[tauri::command]
pub async fn saved_save(
    store: State<'_, Arc<SavedStore>>,
    request: SaveConnection,
) -> AppResult<SavedConnection> {
    let store = Arc::clone(&store);
    tauri::async_runtime::spawn_blocking(move || store.save(request))
        .await
        .map_err(|_| AppError::Storage)?
}

/// Transfers resolve their target from the saved profile, so the profile must
/// not change or disappear while one is running or has remote leftovers.
fn has_pending_transfers(id: &str) -> bool {
    crate::transfers::summaries().iter().any(|job| {
        job.profile_id == id
            && (job.partial.is_some()
                || matches!(
                    job.state.as_str(),
                    "queued" | "connecting" | "transferring" | "cancelling"
                ))
    })
}

#[tauri::command]
pub async fn saved_update(
    store: State<'_, Arc<SavedStore>>,
    request: UpdateConnection,
) -> AppResult<SavedConnection> {
    if has_pending_transfers(&request.id) {
        return Err(AppError::InvalidInput(
            "finish transfers and clean temporary remote files before editing this saved connection"
                .into(),
        ));
    }
    let store = Arc::clone(&store);
    tauri::async_runtime::spawn_blocking(move || store.update(request))
        .await
        .map_err(|_| AppError::Storage)?
}

#[tauri::command]
pub async fn saved_delete(store: State<'_, Arc<SavedStore>>, id: String) -> AppResult<()> {
    if has_pending_transfers(&id) {
        return Err(AppError::InvalidInput("finish transfers and clean temporary remote files before deleting this saved connection".into()));
    }
    let store = Arc::clone(&store);
    tauri::async_runtime::spawn_blocking(move || store.delete(&id))
        .await
        .map_err(|_| AppError::Storage)?
}

/// Decrypt only in native code; the WebView receives a session ID, never auth.
#[derive(serde::Deserialize)]
pub struct SavedConnectRequest {
    id: String,
    cols: u32,
    rows: u32,
    auth: Option<AuthMethod>,
}

#[tauri::command]
pub async fn saved_connect(
    store: State<'_, Arc<SavedStore>>,
    state: State<'_, AppState>,
    request: SavedConnectRequest,
    events: Channel<SessionEvent>,
    output: Channel<InvokeResponseBody>,
) -> AppResult<String> {
    let store = Arc::clone(&store);
    let SavedConnectRequest {
        id,
        cols,
        rows,
        auth,
    } = request;
    let params = tauri::async_runtime::spawn_blocking(move || {
        let params = store.connect_params(&id, auth, cols, rows)?;
        store.mark_used(&id)?;
        Ok::<_, AppError>(params)
    })
    .await
    .map_err(|_| AppError::Storage)??;
    super::ssh::open_session(&state, params, events, output)
}
