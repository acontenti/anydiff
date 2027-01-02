pub mod compare;
pub mod content;
pub mod diff;
pub mod history;
pub mod locator;
pub mod merge;
pub mod moved;
pub mod repository;
pub mod rules;
pub mod similarity;
pub mod source;
mod treediff;
pub mod unified;

pub use compare::{CompareOptions, Comparison, Pair, PairedBy, Status};
pub use content::{Content, LineEnding, TextFormat};
pub use diff::{DiffOptions, Hunk, IgnoredDifferences, LinePattern, Span, TextDiff, Whitespace};
pub use gix::ObjectId;
pub use history::{Blame, BlameCommit, CommitDetails, CommitInfo, HistoryEntry, HistoryOptions};
pub use locator::{Locator, Rev, parse_sides, sides_of_one};
pub use merge::{ChunkKind, Merge, MergeChunk};
pub use moved::{MovedBlock, moved_blocks};
pub use repository::{Conflict, Operation, RefKind, Reference, Repository};
pub use rules::PathRules;
pub use source::{Entry, NodeKind, Source};
pub use treediff::EqualFolder;

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} does not exist")]
    NotFound(String),
    #[error("{0} is not inside a Git repository with a working tree")]
    NoRepository(PathBuf),
    #[error("cannot resolve revision {rev:?}: {message}")]
    BadRevision { rev: String, message: String },
    #[error("{0} is a folder")]
    IsDir(String),
    #[error("{0} is not a folder")]
    NotDir(String),
    #[error("path is not valid UTF-8: {0}")]
    NonUtf8Path(PathBuf),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("Git: {0}")]
    Git(String),
    #[error(
        "the object {0} is not in this partial clone. \
         `git fetch --refetch --no-filter` gets everything that is missing"
    )]
    Missing(ObjectId),
    #[error("{0}")]
    Unsupported(String),
    #[error("bad pattern {pattern:?}: {message}")]
    Pattern { pattern: String, message: String },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
