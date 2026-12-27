//! `bwrap` command-line assembly.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::SANDBOX_EXEC_ARG;
use crate::policy::SandboxPolicy;
use crate::request::SandboxRequest;

const BWRAP_UNSHARE_ALL: &str = "--unshare-all";
const BWRAP_DIE_WITH_PARENT: &str = "--die-with-parent";
const BWRAP_NEW_SESSION: &str = "--new-session";
const BWRAP_CLEARENV: &str = "--clearenv";
const BWRAP_SETENV: &str = "--setenv";
const BWRAP_CHDIR: &str = "--chdir";
const BWRAP_DEV: &str = "--dev";
const BWRAP_PROC: &str = "--proc";
const BWRAP_RO_BIND: &str = "--ro-bind";
const BWRAP_BIND: &str = "--bind";
const BWRAP_RO_BIND_TRY: &str = "--ro-bind-try";
const BWRAP_BIND_TRY: &str = "--bind-try";
const BWRAP_SEPARATOR: &str = "--";
const DEV_DIR: &str = "/dev";
const PROC_DIR: &str = "/proc";

#[derive(Clone, Debug, PartialEq, Eq)]
enum BindSource {
    SelfReadWriteTry,
    SelfReadOnlyTry,
    ExactReadOnly(PathBuf),
    ExactReadWrite(PathBuf),
}

/// The arguments of `bwrap` for `request`. `trampoline` is the program inside
/// that applies the other rules.
pub(crate) fn bwrap_args(trampoline: &Path, request: &SandboxRequest) -> Vec<OsString> {
    let mut argv = base_args();
    let policy = request.policy();
    let mut binds: BTreeMap<PathBuf, BindSource> = BTreeMap::new();
    collect_policy_binds(&mut binds, &policy, trampoline);
    binds.extend(request.mounts.iter().map(|(dest, mount)| {
        let source = mount.source.clone();
        let bind = if mount.writable {
            BindSource::ExactReadWrite(source)
        } else {
            BindSource::ExactReadOnly(source)
        };
        (dest.clone(), bind)
    }));
    push_binds(&mut argv, binds);
    argv.push(OsString::from(BWRAP_CHDIR));
    argv.push(request.working_dir.as_os_str().to_owned());
    for (name, value) in &request.env {
        argv.extend([OsString::from(BWRAP_SETENV), name.clone(), value.clone()]);
    }
    argv.push(OsString::from(BWRAP_SEPARATOR));
    argv.push(trampoline.as_os_str().to_owned());
    argv.push(OsString::from(SANDBOX_EXEC_ARG));
    argv.extend(policy.to_args());
    argv.push(request.program.clone());
    argv.extend(request.args.iter().cloned());
    argv
}

/// The namespace switches every launch starts with: everything unshared,
/// killed with its parent, a new session, an empty environment, and its own
/// `/dev` and `/proc`.
fn base_args() -> Vec<OsString> {
    let mut argv: Vec<OsString> = [
        BWRAP_UNSHARE_ALL,
        BWRAP_DIE_WITH_PARENT,
        BWRAP_NEW_SESSION,
        BWRAP_CLEARENV,
    ]
    .map(OsString::from)
    .to_vec();
    argv.extend([BWRAP_DEV, DEV_DIR, BWRAP_PROC, PROC_DIR].map(OsString::from));
    argv
}

/// Mounts `binds`, parents before children.
fn push_binds(argv: &mut Vec<OsString>, binds: BTreeMap<PathBuf, BindSource>) {
    let mut ordered: Vec<(PathBuf, BindSource)> = binds.into_iter().collect();
    ordered.sort_by(|(a, _), (b, _)| {
        a.components()
            .count()
            .cmp(&b.components().count())
            .then(a.cmp(b))
    });
    for (dest, source) in ordered {
        push_bind(argv, dest, source);
    }
}

fn collect_policy_binds(
    binds: &mut BTreeMap<PathBuf, BindSource>,
    policy: &SandboxPolicy,
    trampoline: &Path,
) {
    let own_mount = |p: &Path| p.starts_with(DEV_DIR) || p.starts_with(PROC_DIR);
    for path in &policy.write {
        if !own_mount(path) {
            binds.insert(path.clone(), BindSource::SelfReadWriteTry);
        }
    }
    let read_only: Vec<&PathBuf> = policy
        .read
        .iter()
        .chain(&policy.execute)
        .filter(|p| !own_mount(p))
        .collect();
    let covered = |path: &Path| {
        policy
            .write
            .iter()
            .chain(read_only.iter().copied())
            .any(|outer| outer != path && path.starts_with(outer))
    };
    for path in read_only.iter().copied() {
        if !covered(path) {
            binds
                .entry(path.clone())
                .or_insert(BindSource::SelfReadOnlyTry);
        }
    }
    // Always keep the trampoline binary readable inside bwrap (even if it sits
    // inside a writable parent such as a build directory).
    let trampoline_covered_ro = read_only
        .iter()
        .copied()
        .any(|outer| outer != trampoline && trampoline.starts_with(outer));
    if !own_mount(trampoline) && !trampoline_covered_ro {
        binds.insert(trampoline.to_path_buf(), BindSource::SelfReadOnlyTry);
    }
}

fn push_bind(argv: &mut Vec<OsString>, dest: PathBuf, source: BindSource) {
    match source {
        BindSource::SelfReadWriteTry => {
            argv.push(OsString::from(BWRAP_BIND_TRY));
            argv.push(dest.as_os_str().to_owned());
            argv.push(dest.into_os_string());
        }
        BindSource::SelfReadOnlyTry => {
            argv.push(OsString::from(BWRAP_RO_BIND_TRY));
            argv.push(dest.as_os_str().to_owned());
            argv.push(dest.into_os_string());
        }
        BindSource::ExactReadWrite(src) => {
            argv.push(OsString::from(BWRAP_BIND));
            argv.push(src.into_os_string());
            argv.push(dest.into_os_string());
        }
        BindSource::ExactReadOnly(src) => {
            argv.push(OsString::from(BWRAP_RO_BIND));
            argv.push(src.into_os_string());
            argv.push(dest.into_os_string());
        }
    }
}

#[cfg(test)]
#[path = "bwrap_args_tests.rs"]
mod tests;
