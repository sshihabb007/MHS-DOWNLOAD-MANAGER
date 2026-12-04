use thiserror::Error;

/// Domain error algebra for all MHS Download Manager layers.
#[derive(Debug, Error)]
pub enum MhsError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    #[error("SSRF policy blocked host or address: {0}")]
    SsrfBlocked(String),

    #[error("unsafe path rejected: {0}")]
    PathUnsafe(String),

    #[error("Windows reserved device name rejected: {0}")]
    ReservedDeviceName(String),

    #[error("secrets vault error: {0}")]
    VaultError(String),

    #[error("checksum mismatch ({algo}): expected {expected}, got {actual}")]
    ChecksumMismatch {
        algo: String,
        expected: String,
        actual: String,
    },

    #[error("invalid checksum specification: {0}")]
    InvalidChecksumSpec(String),

    #[error("unsafe archive rejected: {0}")]
    ArchiveUnsafe(String),

    #[error("media muxer error: {0}")]
    MuxerError(String),

    #[error("DRM-protected media cannot be downloaded: {0}")]
    DrmProtected(String),

    #[error("HTTP status {status}: {message}")]
    HttpStatus { status: u16, message: String },

    #[error("VPN kill-switch blocked transfer: {0}")]
    VpnKillSwitch(String),

    #[error("authentication required: {0}")]
    AuthRequired(String),

    #[error("rate limited: {0}")]
    RateLimited(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("operation cancelled")]
    Cancelled,

    #[error("internal error: {0}")]
    Internal(String),
}

impl From<url::ParseError> for MhsError {
    fn from(err: url::ParseError) -> Self {
        Self::InvalidUrl(err.to_string())
    }
}

/// Convenience result alias using [`MhsError`].
pub type MhsResult<T> = Result<T, MhsError>;
