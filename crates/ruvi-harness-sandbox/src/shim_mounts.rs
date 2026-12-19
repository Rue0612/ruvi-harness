//! Where the command shims go in Zone A (command shims design §2.4).
//!
//! Every copy of a shimmed program on the agent's `PATH` is covered by a
//! read-only mount of the trampoline, which answers as the shim when started
//! under that name. A copy the agent could write to cannot be covered that
//! way, so the agent does not start (fail closed, like the worktree guards).
//!
//! A copy that is a link to a multi-call proxy (rustup's `cargo` link) is
//! left alone: a mount over the proxy would replace every tool it serves
//! (`rustc`, `rustfmt`, ...). That is safe only while Zone A cannot reach the
//! toolchains the proxy runs, so with the toolchain home mounted such a copy
//! stops the launch instead.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::bwrap::{SandboxError, ZoneASpec, is_executable_file};

/// Multi-call proxies that run the real program from a toolchain directory.
pub(crate) const MULTI_CALL_PROXIES: &[&str] = &["rustup"];
/// Why a writable copy cannot be covered.
const REASON_WRITABLE: &str = "the agent can write there";
/// Why a proxy link cannot be left alone when the toolchains are mounted.
const REASON_PROXY_WITH_TOOLCHAINS: &str =
    "it is a link to a toolchain proxy and Zone A can reach the toolchains";

/// The in-zone files to cover with the shim, canonical and sorted. Copies
/// inside a hidden directory are left out: that directory is replaced whole.
///
/// # Errors
/// [`SandboxError::ShimWithoutMcp`] when shims are asked for without the MCP
/// socket, [`SandboxError::ShimUncoverable`] when a copy sits under one of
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
            let uncoverable = |reason| SandboxError::ShimUncoverable {
                program: (*program).to_owned(),
                path: candidate.clone(),
                reason,
            };
            if under(&writable, &candidate) || under(&writable, &canonical) {
                return Err(uncoverable(REASON_WRITABLE));
            }
            if is_proxy_link(&canonical, program) {
                if spec.home.is_some() {
                    return Err(uncoverable(REASON_PROXY_WITH_TOOLCHAINS));
                }
                continue;
            }
            if !under(&hidden, &canonical) {
                mounts.insert(canonical);
            }
        }
    }
    Ok(mounts.into_iter().collect())
}

/// Whether `canonical`, found as `program`, is a multi-call proxy under
/// another name.
fn is_proxy_link(canonical: &Path, program: &str) -> bool {
    canonical
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name != program && MULTI_CALL_PROXIES.contains(&name))
}

#[cfg(test)]
#[path = "shim_mounts_tests.rs"]
mod tests;
