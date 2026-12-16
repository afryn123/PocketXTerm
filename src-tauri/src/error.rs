use serde::Serialize;

/// Errors returned to the frontend. Messages must never contain secrets.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Cloudflare: {0}")]
    Cloudflare(String),
    #[error("Cloudflare sign-in required; open the app to sign in")]
    CloudflareLoginRequired,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("session not found")]
    SessionNotFound,
    #[error("connection failed: {0}")]
    Connection(String),
    #[error("connection timed out")]
    Timeout,
    #[error("authentication failed: {0}")]
    Authentication(String),
    #[error("host key rejected: {0}")]
    HostKeyRejected(String),
    #[error("private key error: {0}")]
    PrivateKey(String),
    #[error("session is closed")]
    SessionClosed,
    #[error("input queue is full; the connection is not keeping up")]
    Backpressure,
    #[error("transfer cancelled")]
    Cancelled,
    #[error("saved connection not found")]
    SavedConnectionNotFound,
    #[error("enter credentials to connect to this saved session")]
    CredentialsRequired,
    #[error("secure storage is unavailable; saved data could not be accessed")]
    Storage,
    #[error("ssh error: {0}")]
    Ssh(String),
}

impl AppError {
    fn kind(&self) -> &'static str {
        match self {
            AppError::Cloudflare(_) => "cloudflare",
            AppError::CloudflareLoginRequired => "cloudflareLoginRequired",
            AppError::InvalidInput(_) => "invalidInput",
            AppError::SessionNotFound => "sessionNotFound",
            AppError::Connection(_) => "connection",
            AppError::Timeout => "timeout",
            AppError::Authentication(_) => "authentication",
            AppError::HostKeyRejected(_) => "hostKeyRejected",
            AppError::PrivateKey(_) => "privateKey",
            AppError::SessionClosed => "sessionClosed",
            AppError::Backpressure => "backpressure",
            AppError::Cancelled => "cancelled",
            AppError::SavedConnectionNotFound => "savedConnectionNotFound",
            AppError::CredentialsRequired => "credentialsRequired",
            AppError::Storage => "storage",
            AppError::Ssh(_) => "ssh",
        }
    }
}

impl From<russh::Error> for AppError {
    fn from(e: russh::Error) -> Self {
        match e {
            russh::Error::ConnectionTimeout
            | russh::Error::KeepaliveTimeout
            | russh::Error::InactivityTimeout => AppError::Timeout,
            russh::Error::IO(io) => AppError::Connection(io.to_string()),
            russh::Error::UnknownKey => {
                AppError::HostKeyRejected("the server host key was not trusted".into())
            }
            _ => AppError::Ssh("the server could not complete the SSH request".into()),
        }
    }
}

#[derive(Serialize)]
struct ErrorPayload<'a> {
    kind: &'a str,
    message: String,
}

impl Serialize for AppError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ErrorPayload {
            kind: self.kind(),
            message: self.to_string(),
        }
        .serialize(serializer)
    }
}

pub type AppResult<T> = Result<T, AppError>;
