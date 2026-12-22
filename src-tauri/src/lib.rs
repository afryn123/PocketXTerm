mod background;
mod cloudflare;
mod commands;
mod error;
mod mobile;
mod sessions;
mod ssh;
mod state;
mod storage;
mod sync;
mod transfers;
mod transport;

use tauri::Manager;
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
        .plugin(cloudflare::init())
        .plugin(background::init())
        .plugin(mobile::local())
        .plugin(mobile::files())
        .plugin(mobile::clipboard())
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
            commands::saved::saved_update,
            commands::saved::saved_delete,
            commands::saved::saved_connect,
            commands::ssh::session_list,
            commands::ssh::session_attach,
            transfers::transfer_start,
            transfers::transfer_list,
            transfers::transfer_cancel,
            transfers::transfer_cleanup,
            transfers::transfer_forget,
            mobile::local_call,
            mobile::file_pick,
            mobile::file_release,
            mobile::terminal_clipboard,
            cloudflare::cloudflare_status,
            cloudflare::cloudflare_login,
            cloudflare::cloudflare_cancel_login,
            cloudflare::cloudflare_forget,
            cloudflare::cloudflare_open_warp,
        ])
        .build(tauri::generate_context!());

    match result {
        Ok(app) => app.run(|app, event| {
            #[cfg(target_os = "android")]
            if let tauri::RunEvent::ExitRequested {
                api, code: None, ..
            } = &event
            {
                if background::active_count() > 0 {
                    api.prevent_exit();
                }
            }
            #[cfg(target_os = "android")]
            if let tauri::RunEvent::ActivityRequested { activity_id, .. } = event {
                let old: Vec<_> = app.webview_windows().into_values().collect();
                let label = format!("main-{activity_id}");
                match tauri::WebviewWindowBuilder::new(
                    app,
                    label,
                    tauri::WebviewUrl::App("index.html".into()),
                )
                .activity_id(activity_id)
                .build()
                {
                    Ok(_) => {
                        for window in old {
                            let _ = window.close();
                        }
                    }
                    Err(_) => tracing::error!("could not rebuild the Android terminal UI"),
                }
            }
            #[cfg(not(target_os = "android"))]
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                let sessions = &app.state::<state::AppState>().sessions;
                sessions.detach_all();
                sessions.close_all();
                transfers::cancel_all();
                cloudflare::cancel_all();
                transfers::platform_ready(false);
            }
        }),
        Err(_) => {
            tracing::error!("failed to run PocketXterm");
            std::process::exit(1);
        }
    }
}
