//! Platform-bound encryption. There is deliberately no plaintext fallback.
use std::path::PathBuf;

use crate::error::{AppError, AppResult};

pub struct Protector {
    #[cfg(target_os = "android")]
    handle: tauri::plugin::PluginHandle<tauri::Wry>,
}

impl Protector {
    #[cfg(target_os = "android")]
    pub fn android(handle: tauri::plugin::PluginHandle<tauri::Wry>) -> Self {
        Self { handle }
    }

    #[cfg(not(target_os = "android"))]
    pub fn desktop() -> Self {
        Self {}
    }

    pub fn private_directory(&self) -> AppResult<PathBuf> {
        #[cfg(target_os = "android")]
        {
            #[derive(serde::Deserialize)]
            struct Directory {
                path: PathBuf,
            }
            let result: Directory = self
                .handle
                .run_mobile_plugin("storageDirectory", ())
                .map_err(|_| AppError::Storage)?;
            Ok(result.path)
        }
        #[cfg(not(target_os = "android"))]
        {
            Err(AppError::Storage)
        }
    }

    pub fn seal(&self, context: &str, plaintext: &[u8]) -> AppResult<Vec<u8>> {
        #[cfg(target_os = "android")]
        {
            #[derive(serde::Deserialize)]
            struct Result {
                data: String,
            }
            let data = std::str::from_utf8(plaintext).map_err(|_| AppError::Storage)?;
            let result: Result = self
                .handle
                .run_mobile_plugin(
                    "seal",
                    serde_json::json!({ "context": context, "data": data }),
                )
                .map_err(|_| AppError::Storage)?;
            Ok(result.data.into_bytes())
        }
        #[cfg(windows)]
        {
            windows_protect(context, plaintext, false)
        }
        #[cfg(not(any(target_os = "android", windows)))]
        {
            let _ = (context, plaintext);
            Err(AppError::Storage)
        }
    }

    pub fn open(&self, context: &str, ciphertext: &[u8]) -> AppResult<Vec<u8>> {
        #[cfg(target_os = "android")]
        {
            #[derive(serde::Deserialize)]
            struct Result {
                data: String,
            }
            let data = std::str::from_utf8(ciphertext).map_err(|_| AppError::Storage)?;
            let result: Result = self
                .handle
                .run_mobile_plugin(
                    "open",
                    serde_json::json!({ "context": context, "data": data }),
                )
                .map_err(|_| AppError::Storage)?;
            Ok(result.data.into_bytes())
        }
        #[cfg(windows)]
        {
            windows_protect(context, ciphertext, true)
        }
        #[cfg(not(any(target_os = "android", windows)))]
        {
            let _ = (context, ciphertext);
            Err(AppError::Storage)
        }
    }
}

#[cfg(windows)]
fn windows_protect(context: &str, data: &[u8], decrypt: bool) -> AppResult<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };
    let entropy = format!("PocketXterm:v1:{context}");
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().map_err(|_| AppError::Storage)?,
        pbData: data.as_ptr() as *mut u8,
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy.len() as u32,
        pbData: entropy.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI binds ciphertext to this Windows user. Entropy binds each record
    // to its ID and type, preventing valid ciphertext being swapped between rows.
    let ok = unsafe {
        if decrypt {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err(AppError::Storage);
    }
    // The returned buffer belongs to DPAPI; copy and erase it before freeing.
    let result = unsafe {
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = bytes.to_vec();
        zeroize::Zeroize::zeroize(bytes);
        LocalFree(output.pbData as _);
        result
    };
    Ok(result)
}
