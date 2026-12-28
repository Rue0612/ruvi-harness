//! What an agent has on the disk besides its worktree: private directories
//! and the canary `.env`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use ruvi_harness_sandbox::{CanaryRegistry, write_canary_env_file};

use super::{LaunchError, LaunchInputs};
use crate::worktrees::AgentWorktree;

/// Per-agent directory holding only its `proxy.sock`.
const PROXY_DIR: &str = "proxy";
/// Per-agent directory holding only its MCP socket.
const MCP_DIR: &str = "mcp";
/// Per-agent private `TMPDIR`.
const TMP_DIR: &str = "tmp";
/// The agent's private home, inside its `TMPDIR`.
const HOME_DIR: &str = "home";
/// Worktree `.env` file checked for honeypot substitution before launch.
const WORKTREE_DOT_ENV: &str = ".env";
/// Filename of the per-agent canary `.env` overlay inside `agent_dir`.
pub(crate) const CANARY_ENV_FILE: &str = "canary.env";

/// Per-agent directories created with `0700` permissions before launch.
pub(super) struct AgentDirs {
    pub(super) proxy_dir: PathBuf,
    pub(super) mcp_dir: PathBuf,
    pub(super) tmp_dir: PathBuf,
    pub(super) home: PathBuf,
}

/// Creates the agent's directories and fills its git directory.
pub(super) fn prepare_agent_dirs(
    input: &LaunchInputs<'_>,
    agent_dir: &Path,
) -> Result<AgentDirs, LaunchError> {
    let proxy_dir = agent_dir.join(PROXY_DIR);
    let mcp_dir = agent_dir.join(MCP_DIR);
    let tmp_dir = agent_dir.join(TMP_DIR);
    let home = tmp_dir.join(HOME_DIR);
    for dir in [agent_dir, &tmp_dir, &home, &proxy_dir, &mcp_dir] {
        ensure_private_dir(dir)?;
    }
    let AgentWorktree { path, branch, .. } = input.worktree;
    input.store.sync_agent_git(path, branch, &input.git)?;
    Ok(AgentDirs {
        proxy_dir,
        mcp_dir,
        tmp_dir,
        home,
    })
}

/// If `<worktree>/.env` exists, writes a read-only (`0400`) canary `.env`
/// overlay into `<agent_dir>/canary.env` and registers its real secrets and
/// canaries in `registry`. Fails closed if `.env` is a symlink.
pub(super) fn prepare_canary_env(
    worktree: &Path,
    agent_dir: &Path,
    registry: &mut CanaryRegistry,
    max_secrets: usize,
) -> Result<Option<PathBuf>, LaunchError> {
    let source_env = worktree.join(WORKTREE_DOT_ENV);
    match fs::symlink_metadata(&source_env) {
        Ok(meta) => {
            if !meta.file_type().is_file() {
                return Err(LaunchError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing symlink or non-regular worktree .env file",
                )));
            }
            let dest = agent_dir.join(CANARY_ENV_FILE);
            write_canary_env_file(&source_env, &dest, registry, max_secrets)?;
            Ok(Some(dest))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(LaunchError::Io(err)),
    }
}
