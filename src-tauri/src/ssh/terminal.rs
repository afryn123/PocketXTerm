//! Interactive PTY shell: pumps bytes between the SSH channel and the UI.
//!
//! Flow control: every byte sent to the UI is counted as "unacked" until the
//! frontend reports that xterm.js has processed it. Above `HIGH_WATERMARK` we
//! stop reading from the SSH channel; russh's bounded channel buffer then
//! fills and TCP backpressure reaches the server. Memory stays bounded even if
//! the webview stalls (e.g. `cat` of a huge file on a slow phone).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use tokio::sync::{mpsc, Notify};

use crate::error::AppResult;

pub const HIGH_WATERMARK: usize = 1024 * 1024;
/// Output chunks are coalesced up to this size to reduce IPC overhead.
const MAX_BATCH: usize = 64 * 1024;

#[derive(Default)]
pub struct FlowControl {
    unacked: AtomicUsize,
    resumed: Notify,
}

impl FlowControl {
    pub fn reset(&self) {
        self.ack(usize::MAX);
    }
    pub fn sent(&self, n: usize) {
        self.unacked.fetch_add(n, Ordering::AcqRel);
    }

    pub fn ack(&self, n: usize) {
        // Saturating: a misbehaving frontend must not underflow the counter.
        let mut cur = self.unacked.load(Ordering::Acquire);
        loop {
            match self.unacked.compare_exchange_weak(
                cur,
                cur.saturating_sub(n),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        if !self.paused() {
            // notify_one stores a permit, so a wakeup is never lost.
            self.resumed.notify_one();
        }
    }

    pub fn paused(&self) -> bool {
        self.unacked.load(Ordering::Acquire) > HIGH_WATERMARK
    }
}

/// Input to the session, processed strictly in order by one task so that
/// keystrokes and resizes cannot be reordered.
#[derive(Debug)]
pub enum SessionInput {
    Data(Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Close,
}

pub enum PumpExit {
    /// The remote shell exited or closed the channel.
    Remote { exit_status: Option<u32> },
    /// The user closed the session.
    Local,
}

pub async fn open_shell(
    handle: &russh::client::Handle<impl russh::client::Handler>,
    term: &str,
    cols: u32,
    rows: u32,
) -> AppResult<Channel<Msg>> {
    let channel = handle.channel_open_session().await?;
    channel
        .request_pty(true, term, cols, rows, 0, 0, &[])
        .await?;
    channel.request_shell(true).await?;
    Ok(channel)
}

pub async fn pump(
    channel: Channel<Msg>,
    mut input: mpsc::Receiver<SessionInput>,
    flow: Arc<FlowControl>,
    mut output: impl FnMut(Vec<u8>),
) -> AppResult<PumpExit> {
    let (mut read, write) = channel.split();
    let mut exit_status = None;

    loop {
        tokio::select! {
            // Input is listed first and polled first so Ctrl+C still gets
            // through while output is flowing heavily.
            biased;

            cmd = input.recv() => match cmd {
                Some(SessionInput::Data(bytes)) => write.data_bytes(bytes).await?,
                Some(SessionInput::Resize { cols, rows }) => write.window_change(cols, rows, 0, 0).await?,
                Some(SessionInput::Close) | None => {
                    let _ = write.eof().await;
                    let _ = write.close().await;
                    return Ok(PumpExit::Local);
                }
            },

            _ = flow.resumed.notified(), if flow.paused() => {}

            msg = read.wait(), if !flow.paused() => {
                let Some(msg) = msg else {
                    return Ok(PumpExit::Remote { exit_status });
                };
                let mut batch = Vec::new();
                let mut closed = handle_msg(msg, &mut batch, &mut exit_status);
                // Coalesce whatever else is already queued, without waiting.
                while !closed && batch.len() < MAX_BATCH {
                    match tokio::time::timeout(Duration::ZERO, read.wait()).await {
                        Ok(Some(next)) => closed = handle_msg(next, &mut batch, &mut exit_status),
                        Ok(None) => closed = true,
                        Err(_) => break,
                    }
                }
                if !batch.is_empty() {
                    flow.sent(batch.len());
                    output(batch);
                }
                if closed {
                    return Ok(PumpExit::Remote { exit_status });
                }
            }
        }
    }
}

/// Appends terminal bytes to `batch`; returns true when the channel is done.
fn handle_msg(msg: ChannelMsg, batch: &mut Vec<u8>, exit_status: &mut Option<u32>) -> bool {
    match msg {
        ChannelMsg::Data { data } => batch.extend_from_slice(&data),
        // With a PTY, stderr is normally merged; show it anyway if sent.
        ChannelMsg::ExtendedData { data, .. } => batch.extend_from_slice(&data),
        ChannelMsg::ExitStatus { exit_status: s } => *exit_status = Some(s),
        ChannelMsg::Close => return true,
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_control_pauses_and_resumes() {
        let flow = FlowControl::default();
        assert!(!flow.paused());
        flow.sent(HIGH_WATERMARK + 1);
        assert!(flow.paused());
        flow.ack(10);
        assert!(!flow.paused());
    }

    #[test]
    fn ack_never_underflows() {
        let flow = FlowControl::default();
        flow.sent(5);
        flow.ack(1_000);
        assert_eq!(flow.unacked.load(Ordering::Acquire), 0);
    }

    #[tokio::test]
    async fn resume_permit_is_not_lost() {
        let flow = Arc::new(FlowControl::default());
        flow.sent(HIGH_WATERMARK + 1);
        // Ack arrives before anyone waits: the stored permit must wake the waiter.
        flow.ack(HIGH_WATERMARK + 1);
        tokio::time::timeout(Duration::from_millis(200), flow.resumed.notified())
            .await
            .expect("waiter should be woken by the stored permit");
    }
}
