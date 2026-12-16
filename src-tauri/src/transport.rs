//! One connection route for both interactive SSH and independent SFTP sessions.
use crate::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TransportMode {
    #[default]
    Direct,
    Warp,
    CloudflareAccess,
}

pub trait SshStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> SshStream for T {}
pub type Stream = Box<dyn SshStream>;

struct Cancellable {
    inner: Stream,
    cancelled: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
}
pub fn cancellable(inner: Stream, token: tokio_util::sync::CancellationToken) -> Stream {
    Box::new(Cancellable {
        inner,
        cancelled: Box::pin(token.cancelled_owned()),
    })
}
fn closed() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::ConnectionAborted,
        "connection cancelled",
    )
}
impl AsyncRead for Cancellable {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.cancelled.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(Err(closed()));
        }
        std::pin::Pin::new(&mut *self.inner).poll_read(cx, buf)
    }
}
impl AsyncWrite for Cancellable {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if self.cancelled.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(Err(closed()));
        }
        std::pin::Pin::new(&mut *self.inner).poll_write(cx, bytes)
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.cancelled.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(Err(closed()));
        }
        std::pin::Pin::new(&mut *self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut *self.inner).poll_shutdown(cx)
    }
}

pub fn trust_host(mode: TransportMode, host: &str) -> String {
    let host = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if mode == TransportMode::CloudflareAccess {
        format!("cloudflare-access|{host}")
    } else {
        host
    }
}

pub async fn connect(
    mode: TransportMode,
    host: &str,
    port: u16,
    interactive: bool,
) -> AppResult<Stream> {
    if mode == TransportMode::Warp {
        crate::cloudflare::require_warp().await?;
    }
    if mode == TransportMode::CloudflareAccess {
        return crate::cloudflare::connect(host, interactive).await;
    }
    let tcp = tokio::time::timeout(std::time::Duration::from_secs(20), TcpStream::connect((host, port)))
        .await.map_err(|_| AppError::Timeout)?.map_err(|_| AppError::Connection(
            if mode == TransportMode::Warp { "private server unreachable; check Cloudflare One Client, DNS and Zero Trust routing" } else { "could not reach SSH server" }.into()))?;
    let _ = tcp.set_nodelay(true);
    Ok(Box::new(tcp))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    #[tokio::test]
    async fn cancelling_silent_handshake_wakes_socket_reader() {
        let (a, _peer) = tokio::io::duplex(64);
        let token = tokio_util::sync::CancellationToken::new();
        let mut stream = cancellable(Box::new(a), token.clone());
        let reader = tokio::spawn(async move {
            let mut b = [0];
            stream.read(&mut b).await
        });
        tokio::task::yield_now().await;
        token.cancel();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(500), reader)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
    }
}
