use std::sync::Arc;
use tauri::{ipc::{Channel, InvokeResponseBody}, State};
use crate::{error::{AppError, AppResult}, ssh::{client::AuthMethod, events::SessionEvent}, state::AppState, storage::{SaveConnection, SavedConnection, SavedStore}};

#[tauri::command]
pub async fn saved_list(store: State<'_, Arc<SavedStore>>) -> AppResult<Vec<SavedConnection>> {
    let store = Arc::clone(&store);
    tauri::async_runtime::spawn_blocking(move || store.list()).await.map_err(|_| AppError::Storage)?
}

#[tauri::command]
pub async fn saved_save(store: State<'_, Arc<SavedStore>>, request: SaveConnection) -> AppResult<SavedConnection> {
    let store = Arc::clone(&store);
    tauri::async_runtime::spawn_blocking(move || store.save(request)).await.map_err(|_| AppError::Storage)?
}

#[tauri::command]
pub async fn saved_delete(store: State<'_, Arc<SavedStore>>, id: String) -> AppResult<()> {
    let store = Arc::clone(&store);
    tauri::async_runtime::spawn_blocking(move || store.delete(&id)).await.map_err(|_| AppError::Storage)?
}

/// Decrypt only in native code; the WebView receives a session ID, never auth.
#[tauri::command]
pub async fn saved_connect(
    store: State<'_, Arc<SavedStore>>,
    state: State<'_, AppState>,
    id: String,
    cols: u32,
    rows: u32,
    auth: Option<AuthMethod>,
    events: Channel<SessionEvent>,
    output: Channel<InvokeResponseBody>,
) -> AppResult<String> {
    let store = Arc::clone(&store);
    let params = tauri::async_runtime::spawn_blocking(move || {
        let params = store.connect_params(&id, auth, cols, rows)?;
        store.mark_used(&id)?;
        Ok::<_, AppError>(params)
    }).await.map_err(|_| AppError::Storage)??;
    super::ssh::open_session(&state, params, events, output)
}
