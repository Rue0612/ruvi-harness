//! Confined Rust symbol parser for 3-way joins backed by `ruvi-harness-indexer`
//! (`docs/decisions/0009-parser-helper-crate.md`, `AGENTS.md` rule 4).
//!
//! `ruvi-harnessd` never links `syn`; all four sides `(base, current, other,
//! joined)` of a Rust file are sent in a single framed batch to the confined
//! `ruvi-harness-indexer` helper via [`index_blobs`].

use std::path::PathBuf;
use std::time::Duration;

use collective::cartography::symbol::{FileSymbols, SymbolError};
use ruvi_harness_sandbox::{Launch, Sandboxes};

use super::{JoinError, SymbolParser};
use crate::cartography::{
    BlobIndex, DEFAULT_BLOB_TIMEOUT, IndexerError, IndexerSandbox, find_indexer, index_blobs,
};

/// Confined Rust symbol parser backed by `ruvi-harness-indexer`.
#[derive(Clone, Debug)]
pub struct IndexerSymbolParser {
    sandbox: IndexerSandbox,
    timeout: Duration,
}

impl IndexerSymbolParser {
    /// Locates `ruvi-harness-indexer` next to `trampoline`, and what makes a
    /// sandbox in `$PATH`.
    pub fn new(trampoline: PathBuf) -> Result<Self, JoinError> {
        let helper = find_indexer(&trampoline).ok_or(JoinError::IndexerNotFound)?;
        let sandboxes = Sandboxes::new(trampoline, std::env::var_os("PATH").as_deref());
        if !sandboxes.available() {
            return Err(JoinError::BubblewrapNotFound);
        }
        Ok(Self::from_sandbox(IndexerSandbox { sandboxes, helper }))
    }

    /// Creates a parser from an explicit [`IndexerSandbox`] and default timeout.
    #[must_use]
    pub fn from_sandbox(sandbox: IndexerSandbox) -> Self {
        Self {
            sandbox,
            timeout: DEFAULT_BLOB_TIMEOUT,
        }
    }

    /// Sets the per-blob timeout passed to [`index_blobs`].
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The underlying confined helper specification.
    #[must_use]
    pub const fn sandbox(&self) -> &IndexerSandbox {
        &self.sandbox
    }
}

impl SymbolParser for IndexerSymbolParser {
    fn parse_rust_file(&self, path: &str, bytes: &[u8]) -> Result<Option<FileSymbols>, JoinError> {
        let mut results = parse_batch(&|| self.sandbox.command(), self.timeout, path, &[bytes])?;
        Ok(results.pop().flatten())
    }

    fn parse_four_sides(
        &self,
        path: &str,
        sides: [&[u8]; 4],
    ) -> Result<[Option<FileSymbols>; 4], JoinError> {
        let results = parse_batch(&|| self.sandbox.command(), self.timeout, path, &sides)?;
        results.try_into().map_err(|_| {
            JoinError::Indexer(IndexerError::NoHello(
                "unexpected answer count from indexer".to_owned(),
            ))
        })
    }
}

/// Sends `blobs` to `launch` via [`index_blobs`] and converts each answer into
/// a validated `Option<FileSymbols>` (fail closed on skipped or invalid symbol
/// lists; propagate invalid repo-relative paths as [`JoinError::InvalidPath`]).
fn parse_batch<L: Launch>(
    launch: &dyn Fn() -> L,
    timeout: Duration,
    path: &str,
    blobs: &[&[u8]],
) -> Result<Vec<Option<FileSymbols>>, JoinError> {
    super::validate_repo_path(path)?;
    let answers = index_blobs(launch, blobs, timeout)?;
    let mut parsed = Vec::with_capacity(answers.len());
    for answer in answers {
        match answer {
            BlobIndex::Symbols { symbols, .. } => {
                match FileSymbols::new(path.to_owned(), symbols) {
                    Ok(file_symbols) => parsed.push(Some(file_symbols)),
                    Err(SymbolError::Path(err)) => {
                        return Err(JoinError::InvalidPath(err.to_string()));
                    }
                    Err(_) => parsed.push(None),
                }
            }
            BlobIndex::Skipped(_) => parsed.push(None),
        }
    }
    Ok(parsed)
}
