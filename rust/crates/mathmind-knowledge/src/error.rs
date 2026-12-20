//! Error type for the knowledge persistence layer.

use std::fmt;

use mathmind_core::MathMindError;

/// Failure while accessing or manipulating the knowledge store.
#[derive(Debug)]
pub enum KnowledgeError {
    /// Domain-level failure (anti-conflation, missing item, checksum, ...).
    Domain(MathMindError),
    /// SQLite failure.
    Sqlite(rusqlite::Error),
    /// JSON encoding/decoding failure.
    Json(serde_json::Error),
    /// Filesystem failure while opening the database.
    Io(std::io::Error),
}

/// Convenient result alias for this crate.
pub type Result<T> = std::result::Result<T, KnowledgeError>;

impl KnowledgeError {
    /// Stable machine-readable error code for API layers.
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::Domain(error) => error.error_code(),
            Self::Sqlite(_) => "SQLITE_ERROR",
            Self::Json(_) => "SERIALIZATION_ERROR",
            Self::Io(_) => "IO_ERROR",
        }
    }

    /// The underlying domain error, when this is one.
    pub fn as_domain(&self) -> Option<&MathMindError> {
        match self {
            Self::Domain(error) => Some(error),
            _ => None,
        }
    }

    /// Whether this wraps a SQLite UNIQUE/PK constraint violation.
    pub fn is_unique_violation(&self) -> bool {
        match self {
            Self::Sqlite(rusqlite::Error::SqliteFailure(inner, _)) => {
                inner.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                    || inner.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
            }
            _ => false,
        }
    }

    /// Whether this wraps a SQLite foreign-key constraint violation.
    pub fn is_foreign_key_violation(&self) -> bool {
        match self {
            Self::Sqlite(rusqlite::Error::SqliteFailure(inner, _)) => {
                inner.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY
            }
            _ => false,
        }
    }

    /// Convert into a [`MathMindError`], preserving domain errors exactly.
    pub fn into_mathmind(self) -> MathMindError {
        match self {
            Self::Domain(error) => error,
            Self::Sqlite(error) => MathMindError::general(format!("sqlite error: {error}")),
            Self::Json(error) => {
                MathMindError::validation(format!("json serialization error: {error}"))
            }
            Self::Io(error) => MathMindError::general(format!("io error: {error}")),
        }
    }
}

impl fmt::Display for KnowledgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Domain(error) => fmt::Display::fmt(error, f),
            Self::Sqlite(error) => write!(f, "sqlite error: {error}"),
            Self::Json(error) => write!(f, "json error: {error}"),
            Self::Io(error) => write!(f, "io error: {error}"),
        }
    }
}

impl std::error::Error for KnowledgeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Domain(error) => Some(error),
            Self::Sqlite(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Io(error) => Some(error),
        }
    }
}

impl From<MathMindError> for KnowledgeError {
    fn from(error: MathMindError) -> Self {
        Self::Domain(error)
    }
}

impl From<rusqlite::Error> for KnowledgeError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<serde_json::Error> for KnowledgeError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<std::io::Error> for KnowledgeError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
