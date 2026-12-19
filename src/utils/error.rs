use thiserror::Error;

/// Unified error type for UniRepo operations.
#[derive(Debug, Error)]
pub enum UniRepoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON parsing error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("Invalid CLI usage: {0}")]
    Cli(String),

    #[error("Invalid package manifest: {0}")]
    ManifestValidation(String),

    #[error("Repository error: {0}")]
    Repository(String),

    #[error("Package not found: {0}")]
    PackageNotFound(String),

    #[error("Security violation: {0}")]
    Security(String),

    #[error("Network error: {0}")]
    Network(String),

    #[error("Archive error: {0}")]
    Archive(String),

    #[error("File conflict detected: {0}")]
    Conflict(String),

    #[error("Permission denied ({0}): try running with elevated privileges (e.g., sudo) or use --apps-dir")]
    Permission(String),

    #[error("Cancelled by user")]
    Cancelled,

    #[error("Operation not yet implemented: {0}")]
    NotImplemented(String),
}

/// Convenience result alias used across UniRepo.
pub type Result<T> = std::result::Result<T, UniRepoError>;
