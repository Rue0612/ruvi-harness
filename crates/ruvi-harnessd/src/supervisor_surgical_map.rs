//! Where `repo_map` takes its symbols: the agent's worktree as it is now.
//!
//! The commit the worktree sits on is indexed from git's objects by the
//! confined reader and parser helper, through the shared per-blob cache, so
//! an unchanged file is parsed once for every agent. The files `git status`
//! shows changed are then read again through the surgical reads (path
//! confined, `head` in the agent's Zone C) and indexed from those bytes; a
//! deleted file leaves the map. So the map agrees with what `read_symbol`
//! answers.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use collective::cartography::symbol::FileSymbols;
use collective::verify::status::{MAX_CHANGED_PATHS, STATUS_ARGS, WorktreeStatus, parse_status};
use serde_json::json;

use crate::agent_shell_git::ShellGit;
use crate::agent_surgical::SurgicalReads;
use crate::agent_surgical_map::{MapFiles, MapSource};
use crate::cartography::{
    BlobIndex, DEFAULT_BLOB_TIMEOUT, FileIndex, Indexer, RUST_SOURCE_SUFFIX, index_blobs,
    index_tree,
};
use crate::git_reader::ObjectId;
use crate::supervisor::Supervisor;
use crate::worktrees::WorktreeStore;

/// The exit code of a run that succeeded.
const EXIT_OK: i32 = 0;

/// The map of one agent's worktree.
#[derive(Debug)]
pub struct WorktreeMap {
    supervisor: Supervisor,
    worktree: PathBuf,
    git: Arc<ShellGit>,
    reads: Arc<SurgicalReads>,
}

impl WorktreeMap {
    /// Maps `worktree`, whose status `git` reads and whose changed files
    /// `reads` reads.
    #[must_use]
    pub fn new(
        supervisor: Supervisor,
        worktree: PathBuf,
        git: Arc<ShellGit>,
        reads: Arc<SurgicalReads>,
    ) -> Self {
        Self {
            supervisor,
            worktree,
            git,
            reads,
        }
    }

    /// The worktree's status, read in Zone C.
    fn status(&self) -> Result<WorktreeStatus, String> {
        let args: Vec<String> = STATUS_ARGS.iter().map(|&arg| arg.to_owned()).collect();
        let run = self.git.run(&args)?;
        if run.exit_code == Some(EXIT_OK) {
            Ok(parse_status(&run.stdout))
        } else {
            Err("git status failed in the worktree".to_owned())
        }
    }

    /// The Rust files of commit `head`, by path, and how many failed.
    fn committed(&self, head: &str) -> Result<(BTreeMap<String, FileSymbols>, usize), String> {
        let store = WorktreeStore::open(&self.worktree, self.supervisor.collective.data_dir())
            .map_err(|err| err.to_string())?;
        let mut reader = self
            .supervisor
            .object_reader(&store)
            .map_err(|(_, line)| line)?;
        let commit = ObjectId::parse(head).map_err(|err| err.to_string())?;
        let tree = reader.tree_of(commit).map_err(|err| err.to_string())?;
        let sandbox = self.supervisor.indexer_sandbox()?;
        let launch = || sandbox.command();
        let mut cache = self.supervisor.index_cache.lock();
        let mut indexer = Indexer {
            reader: &mut reader,
            cache: &mut cache,
            launch: &launch,
            timeout: DEFAULT_BLOB_TIMEOUT,
        };
        let index = index_tree(&mut indexer, tree).map_err(|err| err.to_string())?;
        let mut files = BTreeMap::new();
        let mut failed = 0;
        for (path, file) in index.files {
            match file {
                FileIndex::Symbols { symbols, .. } => {
                    files.insert(path, symbols);
                }
                FileIndex::Skipped(_) => failed += 1,
            }
        }
        Ok((files, failed))
    }
}

impl MapSource for WorktreeMap {
    fn files(&self) -> Result<MapFiles, String> {
        let status = self.status()?;
        if status.truncated {
            // Some changed files are not listed, so the map could show their
            // old symbols as current: refuse instead.
            return Err(format!(
                "more than {MAX_CHANGED_PATHS} files changed; the map cannot tell which \
                 symbols are current"
            ));
        }
        let (mut files, mut unindexed) = match &status.head {
            Some(head) => self.committed(head)?,
            None => (BTreeMap::new(), 0),
        };
        let mut texts = Vec::new();
        for change in status
            .changes
            .iter()
            .filter(|c| c.path.ends_with(RUST_SOURCE_SUFFIX))
        {
            // A changed file's committed symbols no longer describe it.
            files.remove(&change.path);
            if change.deleted {
                continue;
            }
            match self.reads.file(&json!({ "path": change.path })) {
                Ok(read) => texts.push(read),
                Err(_) => unindexed += 1,
            }
        }
        let sandbox = self.supervisor.indexer_sandbox()?;
        let blobs: Vec<&[u8]> = texts.iter().map(|(_, text)| text.as_bytes()).collect();
        let answers = index_blobs(&|| sandbox.command(), &blobs, DEFAULT_BLOB_TIMEOUT)
            .map_err(|err| err.to_string())?;
        for ((path, _), answer) in texts.into_iter().zip(answers) {
            let symbols = match answer {
                BlobIndex::Symbols { symbols, .. } => FileSymbols::new(path.clone(), symbols).ok(),
                BlobIndex::Skipped(_) => None,
            };
            match symbols {
                Some(symbols) => {
                    files.insert(path, symbols);
                }
                None => unindexed += 1,
            }
        }
        Ok(MapFiles {
            files: files.into_values().collect(),
            unindexed,
        })
    }
}
