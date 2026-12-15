//! Structured session events streamed to the frontend over a Tauri channel.
//! Terminal output travels separately as raw bytes (see `terminal.rs`).

use std::sync::Arc;

use serde::Serialize;

use super::host_key::HostKeyInfo;
use crate::sessions::ConnectionState;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SessionEvent {
    #[serde(rename_all = "camelCase")]
    State {
        state: ConnectionState,
        message: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    HostKeyUnknown {
        host: String,
        port: u16,
        key: HostKeyInfo,
    },
    #[serde(rename_all = "camelCase")]
    HostKeyMismatch {
        host: String,
        port: u16,
        expected: HostKeyInfo,
        presented: HostKeyInfo,
    },
    Banner {
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Exit {
        exit_status: Option<u32>,
    },
}

/// Cheap, cloneable sender for session events. Send failures (webview gone)
/// are ignored: the session task notices closure through its own channels.
#[derive(Clone)]
pub struct EventSink(Arc<dyn Fn(SessionEvent) + Send + Sync>);

impl EventSink {
    pub fn new(f: impl Fn(SessionEvent) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub fn send(&self, event: SessionEvent) {
        (self.0)(event);
    }

    pub fn state(&self, state: ConnectionState, message: Option<String>) {
        self.send(SessionEvent::State { state, message });
    }
}
