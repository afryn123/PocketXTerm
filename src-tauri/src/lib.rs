mod commands;
mod error;
mod sessions;
mod ssh;
mod state;
mod storage;

use tracing_subscriber::EnvFilter;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Logs never include credentials, key material or terminal contents.
    let _ = tracing_subscriber::fmt()
        // Do not allow RUST_LOG to enable SSH packet/authentication tracing.
        .with_env_filter(EnvFilter::new("info,russh=warn"))
        .with_ansi(false)
        .try_init();

    let result = tauri::Builder::default()
        .plugin(storage::init())
        .invoke_handler(tauri::generate_handler![
            commands::ssh::ssh_connect,
            commands::ssh::ssh_write,
            commands::ssh::ssh_resize,
            commands::ssh::ssh_ack,
            commands::ssh::ssh_host_key_respond,
            commands::ssh::ssh_disconnect,
            commands::ssh::ssh_session_count,
            commands::saved::saved_list,
            commands::saved::saved_save,
            commands::saved::saved_delete,
            commands::saved::saved_connect,
        ])
        .run(tauri::generate_context!());

    if let Err(e) = result {
        tracing::error!(error = %e, "failed to run PocketXterm");
        std::process::exit(1);
    }
}
