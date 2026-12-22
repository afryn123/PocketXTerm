use tauri::{
    plugin::{Builder, TauriPlugin},
    Wry,
};
#[cfg(target_os = "android")]
pub static FILES: std::sync::OnceLock<tauri::plugin::PluginHandle<Wry>> =
    std::sync::OnceLock::new();
#[cfg(target_os = "android")]
static LOCAL: std::sync::OnceLock<tauri::plugin::PluginHandle<Wry>> = std::sync::OnceLock::new();

#[cfg(target_os = "android")]
static CLIPBOARD: std::sync::OnceLock<tauri::plugin::PluginHandle<Wry>> =
    std::sync::OnceLock::new();

pub fn clipboard() -> TauriPlugin<Wry> {
    Builder::new("terminal-clipboard")
        .setup(|_, api| {
            #[cfg(target_os = "android")]
            {
                let _ = CLIPBOARD.set(
                    api.register_android_plugin("com.pocketxterm.app", "TerminalClipboardPlugin")?,
                );
            }
            #[cfg(not(target_os = "android"))]
            let _ = api;
            Ok(())
        })
        .build()
}

#[tauri::command]
pub async fn terminal_clipboard(
    text: Option<String>,
) -> crate::error::AppResult<serde_json::Value> {
    #[cfg(target_os = "android")]
    {
        if text.as_ref().is_some_and(|s| s.len() > 256 * 1024) {
            return Err(crate::error::AppError::InvalidInput(
                "Selection too large".into(),
            ));
        }
        let action = if text.is_some() { "copy" } else { "paste" };
        CLIPBOARD
            .get()
            .ok_or(crate::error::AppError::SessionClosed)?
            .run_mobile_plugin_async(action, serde_json::json!({ "text": text }))
            .await
            .map_err(|_| crate::error::AppError::InvalidInput("Clipboard unavailable".into()))
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = text;
        Err(crate::error::AppError::InvalidInput(
            "Use the system clipboard".into(),
        ))
    }
}

pub fn local() -> TauriPlugin<Wry> {
    Builder::new("local-shell")
        .setup(|_, api| {
            #[cfg(target_os = "android")]
            {
                let _ = LOCAL
                    .set(api.register_android_plugin("com.pocketxterm.app", "LocalShellPlugin")?);
            }
            #[cfg(not(target_os = "android"))]
            let _ = api;
            Ok(())
        })
        .build()
}

#[tauri::command]
pub async fn local_call(
    webview: tauri::Webview,
    args: serde_json::Value,
) -> crate::error::AppResult<serde_json::Value> {
    if args.to_string().len() > 100_000 {
        return Err(crate::error::AppError::InvalidInput(
            "local input is too large".into(),
        ));
    }
    if args.get("command").and_then(|v| v.as_i64()) == Some(1) {
        crate::background::work_started()?;
    }
    #[cfg(target_os = "android")]
    {
        LOCAL
            .get()
            .ok_or(crate::error::AppError::SessionClosed)?
            .run_mobile_plugin_with_webview_async(&webview, "call", args)
            .await
            .map_err(|_| {
                crate::error::AppError::InvalidInput(
                    "Local shell unavailable. Install the matching Local Shell companion APK."
                        .into(),
                )
            })
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (webview, args);
        Err(crate::error::AppError::InvalidInput(
            "local shell is available on Android".into(),
        ))
    }
}

#[tauri::command]
pub async fn file_pick(
    webview: tauri::Webview,
    directory: bool,
) -> crate::error::AppResult<serde_json::Value> {
    #[cfg(target_os = "android")]
    {
        FILES
            .get()
            .ok_or(crate::error::AppError::Storage)?
            .run_mobile_plugin_with_webview_async(
                &webview,
                "pick",
                serde_json::json!({"directory": directory}),
            )
            .await
            .map_err(|_| crate::error::AppError::InvalidInput("file picker is unavailable".into()))
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (webview, directory);
        Err(crate::error::AppError::InvalidInput(
            "Android file picker is required".into(),
        ))
    }
}

#[tauri::command]
pub async fn file_release(id: String) -> crate::error::AppResult<()> {
    #[cfg(target_os = "android")]
    {
        let _: serde_json::Value = FILES
            .get()
            .ok_or(crate::error::AppError::Storage)?
            .run_mobile_plugin_async("release", serde_json::json!({"id": id}))
            .await
            .map_err(|_| crate::error::AppError::Storage)?;
    }
    #[cfg(not(target_os = "android"))]
    let _ = id;
    Ok(())
}
pub fn files() -> TauriPlugin<Wry> {
    Builder::new("file-source")
        .setup(|_, api| {
            #[cfg(target_os = "android")]
            {
                let _ = FILES
                    .set(api.register_android_plugin("com.pocketxterm.app", "FileSourcePlugin")?);
            }
            #[cfg(not(target_os = "android"))]
            let _ = api;
            Ok(())
        })
        .build()
}
