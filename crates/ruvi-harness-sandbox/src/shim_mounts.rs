//! Where the command shims go in Zone A (command shims design §2.4).
//!
//! Every copy of a shimmed program on the agent's `PATH` is covered by a
//! read-only mount of the harness's program, which answers as the shim when started
//! under that name. A copy the agent could write to cannot be covered that
//! way, so the agent does not start (fail closed, like the worktree guards).
//!
//! A copy can be a link to a multi-call proxy (rustup links `cargo`, `rustc`
//! and the rest to itself): the mount then lands on the proxy and covers
//! every name it serves, which is why the shim answers for all of them.
//! Shims never run with the toolchain home mounted, because the real
//! toolchains there could be named by their full path.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::run_capped::is_executable_file;
use crate::zone_specs::{SandboxError, ZoneASpec};

/// The in-zone files to cover with the shim, canonical and sorted. Copies
/// inside a hidden directory are left out: that directory is replaced whole.
///
/// # Errors
/// [`SandboxError::ShimWithoutMcp`] when shims are asked for without the MCP
/// socket, [`SandboxError::ShimWithToolchainHome`] when the toolchain home is
/// mounted, [`SandboxError::ShimUncoverable`] when a copy sits under one of
/// `writable`, or an I/O error resolving a copy.
pub(crate) fn shim_mounts(
    spec: &ZoneASpec<'_>,
    writable: &[PathBuf],
) -> Result<Vec<PathBuf>, SandboxError> {
    if spec.shimmed_programs.is_empty() {
        return Ok(Vec::new());
    }
    if spec.mcp_socket_dir.is_none() {
        return Err(SandboxError::ShimWithoutMcp);
    }
    if spec.home.is_some() {
        return Err(SandboxError::ShimWithToolchainHome);
    }
    let writable: Vec<PathBuf> = writable
        .iter()
        .flat_map(|dir| {
            [
                dir.clone(),
                fs::canonicalize(dir).unwrap_or_else(|_| dir.clone()),
            ]
        })
        .collect();
    let hidden: Vec<PathBuf> = spec
        .hidden_dirs
        .iter()
        .map(|dir| fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()))
        .collect();
    let dirs: Vec<PathBuf> = spec
        .path_var
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect();
    let mut mounts = BTreeSet::new();
    for program in spec.shimmed_programs {
        for dir in &dirs {
            let candidate = dir.join(program);
            if !is_executable_file(&candidate) {
                continue;
            }
            let canonical = fs::canonicalize(&candidate)?;
            let under = |roots: &[PathBuf], path: &Path| roots.iter().any(|r| path.starts_with(r));
            if under(&writable, &candidate) || under(&writable, &canonical) {
                return Err(SandboxError::ShimUncoverable {
                    program: (*program).to_owned(),
                    path: candidate,
                });
            }
            if !under(&hidden, &canonical) {
                mounts.insert(canonical);
            }
        }
    }
    Ok(mounts.into_iter().collect())
}

#[cfg(test)]
#[path = "shim_mounts_tests.rs"]
mod tests;
