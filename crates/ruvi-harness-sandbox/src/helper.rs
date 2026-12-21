//! Confined helpers: harness processes that read hostile input but are not
//! agents, such as the code cartography's git reader and parser helper
//! (`docs/cartography-design.md` §1, §2b).
//!
//! A helper runs inside a top-level `bwrap --unshare-all` (no network
//! namespace shared, so no TCP, UDP or DNS; its own PID, IPC and mount
//! namespaces; only the paths of its policy mounted, read-only unless the
//! policy writes them) around the Landlock trampoline (`<trampoline>
//! sandbox-exec ...`), which applies the same policy and its rlimits. It
//! gets no worktree, no `TMPDIR` and only the environment it names.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::SANDBOX_EXEC_ARG;
use crate::bwrap::BUBBLEWRAP_PROGRAM;
use crate::bwrap_args::{BindSource, base_args, collect_policy_binds, push_binds};
use crate::bwrap_exec::find_executable;
use crate::policy::SandboxPolicy;

const BWRAP_SETENV: &str = "--setenv";
const BWRAP_CHDIR: &str = "--chdir";
const BWRAP_SEPARATOR: &str = "--";

/// What a helper may touch and see.
#[derive(Clone, Copy, Debug)]
pub struct HelperSpec<'a> {
    /// The allow list, applied by both `bwrap` (mounts) and Landlock.
    pub policy: &'a SandboxPolicy,
    /// Working directory inside the sandbox; must be covered by the policy.
    pub working_dir: &'a Path,
    /// The helper's whole environment.
    pub env: &'a [(&'a str, &'a str)],
}

/// The `bwrap` executable in the absolute directories of `path_var`.
#[must_use]
pub fn find_bubblewrap(path_var: Option<&OsStr>) -> Option<PathBuf> {
    find_executable(BUBBLEWRAP_PROGRAM, path_var)
}

/// The `bwrap` arguments that run `program args` as a helper through
/// `trampoline`.
#[must_use]
pub fn helper_bwrap_args(
    trampoline: &Path,
    spec: &HelperSpec<'_>,
    program: &OsStr,
    args: &[OsString],
) -> Vec<OsString> {
    let mut bwrap = base_args();
    let mut binds: BTreeMap<PathBuf, BindSource> = BTreeMap::new();
    collect_policy_binds(&mut binds, spec.policy, trampoline);
    push_binds(&mut bwrap, binds);
    bwrap.push(OsString::from(BWRAP_CHDIR));
    bwrap.push(spec.working_dir.as_os_str().to_owned());
    for (key, value) in spec.env {
        bwrap.extend([BWRAP_SETENV, key, value].map(OsString::from));
    }
    bwrap.push(OsString::from(BWRAP_SEPARATOR));
    bwrap.push(trampoline.as_os_str().to_owned());
    bwrap.push(OsString::from(SANDBOX_EXEC_ARG));
    bwrap.extend(spec.policy.to_args());
    bwrap.push(program.to_owned());
    bwrap.extend(args.iter().cloned());
    bwrap
}

#[cfg(test)]
#[path = "helper_tests.rs"]
mod tests;
