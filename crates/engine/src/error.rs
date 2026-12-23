//! Engine errors, shaped for callers to map to HTTP statuses or CLI messages.

use hangar_store::StoreError;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// The thing asked for does not exist.
    #[error("{0} not found")]
    NotFound(String),
    /// The request itself is wrong.
    #[error("{0}")]
    Invalid(String),
    /// The request conflicts with the current state (already decided, still running).
    #[error("{0}")]
    Conflict(String),
    #[error("storage: {0}")]
    Store(StoreError),
    #[error("{0}")]
    Io(String),
    /// A Change… step was refused, and why in a word the page can read: `stale` (the files changed), `no_load` (the result
    /// would not load), `verify` (the ticks leave nothing it may write), `untried`, `widening` or `io`.
    #[error("{message}")]
    Refused { kind: &'static str, conflict: bool, message: String },
}

impl From<StoreError> for EngineError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::NotFound(what) => EngineError::NotFound(what),
            other => EngineError::Store(other),
        }
    }
}

impl From<std::io::Error> for EngineError {
    fn from(e: std::io::Error) -> Self {
        EngineError::Io(e.to_string())
    }
}
