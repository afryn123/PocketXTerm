use crate::{sessions::SessionManager, state::AppState};
#[cfg(target_os = "android")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Wry,
};

static SESSIONS: OnceLock<Arc<SessionManager>> = OnceLock::new();
static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
#[cfg(target_os = "android")]
static EXTERNAL: AtomicUsize = AtomicUsize::new(0);
#[cfg(target_os = "android")]
static PLATFORM: OnceLock<tauri::plugin::PluginHandle<Wry>> = OnceLock::new();

#[cfg(target_os = "android")]
pub fn active_count() -> usize {
    SESSIONS.get().map_or(0, |s| s.count())
        + EXTERNAL.load(Ordering::Acquire)
        + crate::transfers::active_count()
        + crate::cloudflare::active_logins()
}

pub fn work_started() -> crate::error::AppResult<()> {
    start(false)
}
pub fn transfer_started() -> crate::error::AppResult<()> {
    start(true)
}
fn start(transfer: bool) -> crate::error::AppResult<()> {
    #[cfg(target_os = "android")]
    {
        let platform = PLATFORM
            .get()
            .ok_or(crate::error::AppError::SessionClosed)?;
        platform
            .run_mobile_plugin::<serde_json::Value>(
                "start",
                serde_json::json!({"transfer": transfer}),
            )
            .map_err(|_| {
                crate::error::AppError::InvalidInput("open the app to start background work".into())
            })?;
    }
    #[cfg(not(target_os = "android"))]
    let _ = transfer;
    Ok(())
}

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("background")
        .setup(|app, api| {
            let _ = APP.set(app.clone());
            let _ = SESSIONS.set(app.state::<AppState>().sessions.clone());
            #[cfg(target_os = "android")]
            {
                let _ = PLATFORM
                    .set(api.register_android_plugin("com.pocketxterm.app", "BackgroundPlugin")?);
            }
            #[cfg(not(target_os = "android"))]
            let _ = api;
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use jni::{
        objects::{JClass, JString},
        sys::{jboolean, jint, jstring},
        JNIEnv,
    };

    #[no_mangle]
    pub extern "system" fn Java_com_pocketxterm_app_NativeBridge_snapshot(
        env: JNIEnv,
        _: JClass,
    ) -> jstring {
        let value = serde_json::json!({"sessions": SESSIONS.get().map_or(0, |s| s.count()), "local": EXTERNAL.load(Ordering::Acquire), "auth": crate::cloudflare::active_logins(), "transfers": crate::transfers::summaries()});
        env.new_string(value.to_string())
            .map(|s| s.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_com_pocketxterm_app_NativeBridge_setLocalCount(
        _: JNIEnv,
        _: JClass,
        count: jint,
    ) {
        EXTERNAL.store(count.clamp(0, 8) as usize, Ordering::Release);
    }

    #[no_mangle]
    pub extern "system" fn Java_com_pocketxterm_app_NativeBridge_suspendUi(_: JNIEnv, _: JClass) {
        if let Some(sessions) = SESSIONS.get() {
            sessions.detach_all();
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_pocketxterm_app_NativeBridge_stopAll(_: JNIEnv, _: JClass) {
        crate::cloudflare::cancel_all();
        if let Some(sessions) = SESSIONS.get() {
            sessions.close_all();
        }
        crate::transfers::cancel_all();
    }
    #[no_mangle]
    pub extern "system" fn Java_com_pocketxterm_app_NativeBridge_cancelAllTransfers(
        _: JNIEnv,
        _: JClass,
    ) {
        crate::transfers::cancel_all();
    }
    #[no_mangle]
    pub extern "system" fn Java_com_pocketxterm_app_NativeBridge_transferReady(
        _: JNIEnv,
        _: JClass,
        ready: jboolean,
    ) {
        crate::transfers::platform_ready(ready != 0);
    }

    #[no_mangle]
    pub extern "system" fn Java_com_pocketxterm_app_NativeBridge_cancelTransfer(
        mut env: JNIEnv,
        _: JClass,
        id: JString,
    ) {
        if let Ok(id) = env.get_string(&id) {
            crate::transfers::cancel(&id.to_string_lossy());
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_com_pocketxterm_app_NativeBridge_finishIdle(
        _: JNIEnv,
        _: JClass,
        explicit_exit: jboolean,
    ) {
        if active_count() == 0 {
            if let Some(app) = APP.get() {
                if explicit_exit != 0 || app.webview_windows().is_empty() {
                    app.exit(0);
                }
            }
        }
    }
}
