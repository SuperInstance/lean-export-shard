//! Error and validation-violation types.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// 1-based line number in the stream.
    pub line: u64,
    /// 0-based byte offset of the start of the offending line in the stream.
    pub offset: u64,
    /// Offending constant/index name when applicable.
    pub name: Option<String>,
    pub message: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {} byte offset {}: {}",
            self.line, self.offset, self.message
        )
    }
}

#[derive(Debug)]
pub enum ShardError {
    Io(std::io::Error),
    Json {
        line: u64,
        offset: u64,
        message: String,
    },
    InvalidSource(String),
    InvalidShard(Vec<Violation>),
    Budget(String),
    Index(String),
    MalformedManifest(String),
    Usage(String),
}

impl fmt::Display for ShardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShardError::Io(e) => write!(f, "i/o error: {e}"),
            ShardError::Json {
                line,
                offset,
                message,
            } => {
                write!(
                    f,
                    "invalid JSON at line {line} byte offset {offset}: {message}"
                )
            }
            ShardError::InvalidSource(m) => write!(f, "invalid source prefix: {m}"),
            ShardError::InvalidShard(vs) => {
                write!(f, "invalid shard ({} violation(s))", vs.len())?;
                for v in vs {
                    write!(f, "\n  {v}")?;
                }
                Ok(())
            }
            ShardError::Budget(m) => write!(f, "budget error: {m}"),
            ShardError::Index(m) => write!(f, "index error: {m}"),
            ShardError::MalformedManifest(m) => write!(f, "malformed manifest: {m}"),
            ShardError::Usage(m) => write!(f, "usage error: {m}"),
        }
    }
}

impl std::error::Error for ShardError {}

impl From<std::io::Error> for ShardError {
    fn from(e: std::io::Error) -> Self {
        ShardError::Io(e)
    }
}

impl From<lean_export_index::IndexError> for ShardError {
    fn from(e: lean_export_index::IndexError) -> Self {
        ShardError::Index(e.to_string())
    }
}
