use crate::error::AppError;
#[cfg(test)]
use crate::error::AppResult;
use futures_util::{Sink, Stream};
use std::{
    future::Future,
    io,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
};
use tokio_tungstenite::{
    tungstenite::{self, client::IntoClientRequest, protocol::WebSocketConfig, Message},
    MaybeTlsStream, WebSocketStream,
};
use tokio_util::sync::CancellationToken;

pub enum OpenError {
    LoginRequired,
    Failure(AppError),
}
pub async fn open(
    host: &str,
    token: Option<&str>,
) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>, OpenError> {
    let mut request = format!("wss://{host}/")
        .into_client_request()
        .map_err(|_| {
            OpenError::Failure(AppError::InvalidInput("invalid tunnel hostname".into()))
        })?;
    if let Some(token) = token {
        let mut header = tungstenite::http::HeaderValue::from_str(token)
            .map_err(|_| OpenError::Failure(AppError::Cloudflare("invalid Access token".into())))?;
        header.set_sensitive(true);
        request.headers_mut().insert("cf-access-token", header);
    }
    let config = WebSocketConfig::default()
        .read_buffer_size(64 * 1024)
        .write_buffer_size(64 * 1024)
        .max_write_buffer_size(256 * 1024)
        .max_message_size(Some(1024 * 1024))
        .max_frame_size(Some(1024 * 1024));
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        tokio_tungstenite::connect_async_with_config(request, Some(config), true),
    )
    .await;
    match result {
        Ok(Ok((stream, _))) => Ok(stream),
        Ok(Err(tungstenite::Error::Http(response))) => {
            let code = response.status().as_u16();
            let access_redirect = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|value| {
                    url::Url::parse(value)
                        .or_else(|_| url::Url::parse(&format!("https://{host}{value}")))
                        .is_ok_and(|u| {
                            u.scheme() == "https" && u.path().starts_with("/cdn-cgi/access/login")
                        })
                });
            if code == 401 || (code == 302 && access_redirect) {
                Err(OpenError::LoginRequired)
            } else {
                Err(OpenError::Failure(AppError::Cloudflare(if code == 403 {
                    "Cloudflare denied access; check its Access/Gateway policy".into()
                } else {
                    format!("tunnel handshake returned HTTP {code}; check the published SSH route")
                })))
            }
        }
        Err(_) => Err(OpenError::Failure(AppError::Timeout)),
        Ok(Err(_)) => Err(OpenError::Failure(AppError::Cloudflare(
            "could not establish a verified TLS/WebSocket tunnel".into(),
        ))),
    }
}

/// No forwarding port or background pump. Dropping this stream drops the socket.
pub struct TunnelStream {
    _owner: std::sync::Arc<dyn Send + Sync>,
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    pending: tungstenite::Bytes,
    cancelled: Pin<Box<dyn Future<Output = ()> + Send>>,
}
impl TunnelStream {
    pub fn new(
        socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
        cancel: CancellationToken,
        owner: std::sync::Arc<dyn Send + Sync>,
    ) -> Self {
        Self {
            _owner: owner,
            socket,
            pending: Default::default(),
            cancelled: Box::pin(cancel.cancelled_owned()),
        }
    }
    fn stopped(&mut self, cx: &mut Context<'_>) -> bool {
        self.cancelled.as_mut().poll(cx).is_ready()
    }
}
fn io_error() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "Cloudflare tunnel closed")
}
impl AsyncRead for TunnelStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.stopped(cx) {
            return Poll::Ready(Err(io_error()));
        }
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        for _ in 0..32 {
            if !self.pending.is_empty() {
                let size = self.pending.len().min(buf.remaining());
                buf.put_slice(&self.pending.split_to(size));
                return Poll::Ready(Ok(()));
            }
            match futures_util::ready!(Pin::new(&mut self.socket).poll_next(cx)) {
                Some(Ok(Message::Binary(bytes))) => self.pending = bytes,
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => return Poll::Ready(Ok(())),
                _ => return Poll::Ready(Err(io_error())),
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}
impl AsyncWrite for TunnelStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.stopped(cx) {
            return Poll::Ready(Err(io_error()));
        }
        futures_util::ready!(Pin::new(&mut self.socket).poll_ready(cx)).map_err(|_| io_error())?;
        let count = bytes.len().min(64 * 1024);
        Pin::new(&mut self.socket)
            .start_send(Message::Binary(bytes[..count].to_vec().into()))
            .map_err(|_| io_error())?;
        Poll::Ready(Ok(count))
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.stopped(cx) {
            return Poll::Ready(Err(io_error()));
        }
        Pin::new(&mut self.socket)
            .poll_flush(cx)
            .map_err(|_| io_error())
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket)
            .poll_close(cx)
            .map_err(|_| io_error())
    }
}

#[cfg(test)]
pub async fn connect_public_probe(host: &str) -> AppResult<String> {
    use futures_util::StreamExt;
    let mut socket = open(host, None)
        .await
        .map_err(|_| AppError::Cloudflare("public tunnel probe failed".into()))?;
    let banner = tokio::time::timeout(Duration::from_secs(10), socket.next())
        .await
        .map_err(|_| AppError::Timeout)?;
    let result = match banner {
        Some(Ok(Message::Binary(bytes))) if bytes.starts_with(b"SSH-2.0-") => Ok(
            "SSH banner received over verified WSS; no SSH authentication or host trust performed"
                .into(),
        ),
        _ => Err(AppError::Cloudflare(
            "tunnel did not return an SSH banner".into(),
        )),
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    #[tokio::test]
    async fn streams_binary_data_and_cancellation_releases_socket_and_owner() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
            socket
                .send(Message::Ping(vec![1, 2, 3].into()))
                .await
                .unwrap();
            while let Some(Ok(message)) = socket.next().await {
                if let Message::Binary(bytes) = message {
                    if socket.send(Message::Binary(bytes)).await.is_err() {
                        break;
                    }
                }
            }
        });
        let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}/"))
            .await
            .unwrap();
        let token = CancellationToken::new();
        let owner = std::sync::Arc::new(());
        let mut stream = TunnelStream::new(socket, token.clone(), owner.clone());
        for i in 0..16 {
            let expected = vec![i as u8; 32768];
            stream.write_all(&expected).await.unwrap();
            stream.flush().await.unwrap();
            let mut actual = vec![0; expected.len()];
            tokio::time::timeout(Duration::from_secs(2), stream.read_exact(&mut actual))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(actual, expected);
        }
        token.cancel();
        let mut byte = [0];
        assert!(
            tokio::time::timeout(Duration::from_millis(500), stream.read(&mut byte))
                .await
                .unwrap()
                .is_err()
        );
        drop(stream);
        assert_eq!(std::sync::Arc::strong_count(&owner), 1);
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
    }
}
