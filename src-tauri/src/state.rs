use std::sync::Arc;

use crate::sessions::SessionManager;
use crate::ssh::host_key::KnownHosts;

#[derive(Default)]
pub struct AppState {
    pub sessions: Arc<SessionManager>,
    pub known_hosts: Arc<KnownHosts>,
}
