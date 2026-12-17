//! Mutex access shared by the whole backend.

use std::sync::{Mutex, MutexGuard, PoisonError};

pub trait LockExt<T> {
    /// Locks the mutex even if a previous holder panicked. Every guarded
    /// value here stays consistent across a panic (maps, flags, tokens), and
    /// refusing to run on would only turn one panic into a stuck app.
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T> LockExt<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
