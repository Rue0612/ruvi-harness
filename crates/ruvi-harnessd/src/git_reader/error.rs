//! Errors of the git reader.

use super::listing::MalformedOutput;
use super::object_id::ObjectId;
use super::shim::ShimError;

/// Why a read failed. Every variant fails closed: nothing is returned that
/// was not checked.
#[derive(Debug, thiserror::Error)]
pub enum GitReadError {
    /// The shim could not be prepared.
    #[error(transparent)]
    Shim(#[from] ShimError),
    /// No git program was found in `$PATH`.
    #[error("git was not found in PATH")]
    GitNotFound,
    /// No `bwrap` program was found in `$PATH`: reader processes never run
    /// without their namespaces.
    #[error("bwrap (bubblewrap) was not found in PATH; install it to read repositories")]
    BubblewrapNotFound,
    /// The daemon's own program, which starts every confined process, is
    /// unknown.
    #[error("no sandbox trampoline")]
    NoTrampoline,
    /// Git is older than the version floor, or its version is unknown.
    #[error("git {found} is below the reader's version floor (CVE-2026-111760); update git")]
    GitTooOld {
        /// What `git version` printed (trimmed).
        found: String,
    },
    /// A git process could not be started.
    #[error("cannot start git {command}: {source}")]
    Spawn {
        /// The git subcommand.
        command: &'static str,
        /// Why.
        source: std::io::Error,
    },
    /// Git passed its wall-clock deadline and was killed.
    #[error("git {command} did not answer in time and was stopped")]
    Timeout {
        /// The git subcommand.
        command: &'static str,
    },
    /// Git printed more than the reader accepts.
    #[error("git {command} printed more than the reader accepts")]
    OutputTooLarge {
        /// The git subcommand.
        command: &'static str,
    },
    /// Git (or the sandbox trampoline) exited unsuccessfully.
    #[error("git {command} failed: {detail}")]
    Failed {
        /// The git subcommand.
        command: &'static str,
        /// Exit status and the start of stderr.
        detail: String,
    },
    /// Git's output had an unexpected format.
    #[error(transparent)]
    Malformed(#[from] MalformedOutput),
    /// The object does not exist (or is not of the expected type).
    #[error("object {id} is missing or not a {expected}")]
    NotFound {
        /// The requested object.
        id: ObjectId,
        /// The type that was asked for.
        expected: &'static str,
    },
}
