//! `bwrap` command-line assembly and worktree read-only mount guards.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::bwrap::{
    PROTECTED_WORKTREE_DIRS, PROTECTED_WORKTREE_FILES, SandboxError, StubGuard, WORKTREE_DOT_ENV,
    WORKTREE_DOT_GIT,
};
use crate::path_guard::PathEscapeError;
use crate::policy::SandboxPolicy;
use crate::{NO_GLOBAL_CONFIG, SANDBOX_EXEC_ARG};

const BWRAP_UNSHARE_ALL: &str = "--unshare-all";
const BWRAP_DIE_WITH_PARENT: &str = "--die-with-parent";
const BWRAP_NEW_SESSION: &str = "--new-session";
const BWRAP_CLEARENV: &str = "--clearenv";
const BWRAP_SETENV: &str = "--setenv";
const BWRAP_CHDIR: &str = "--chdir";
const BWRAP_DEV: &str = "--dev";
const BWRAP_PROC: &str = "--proc";
const BWRAP_RO_BIND: &str = "--ro-bind";
const BWRAP_RO_BIND_TRY: &str = "--ro-bind-try";
const BWRAP_BIND_TRY: &str = "--bind-try";
const BWRAP_SEPARATOR: &str = "--";
const DEV_DIR: &str = "/dev";
const PROC_DIR: &str = "/proc";
const DEV_NULL: &str = "/dev/null";
/// Prefix matching worktree `.env.*` secret files (e.g., `.env.local`,
/// `.env.production`).
const DOT_ENV_VARIANT_PREFIX: &str = ".env.";
/// Non-secret `.env.*` template suffixes that remain readable inside sandboxes.
const ALLOWED_ENV_TEMPLATE_SUFFIXES: &[&str] = &["example", "sample", "template"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BindSource {
    SelfReadWriteTry,
    SelfReadOnlyTry,
    ExactReadOnly(PathBuf),
}

pub(crate) struct LaunchInputs<'a> {
    pub policy: &'a SandboxPolicy,
    pub worktree: &'a Path,
    pub tmp_dir: &'a Path,
    pub cargo_target_dir: Option<&'a Path>,
    pub canary_env_file: Option<&'a Path>,
    pub path_var: Option<&'a OsStr>,
    pub extra_env: &'a [(&'a str, &'a str)],
    pub read_only_files: &'a [(&'a Path, &'a Path)],
    pub empty_ro_dir: &'a Path,
}

pub(crate) fn build_bwrap_args(
    trampoline: &Path,
    inputs: &LaunchInputs<'_>,
    program: &OsStr,
    program_args: &[OsString],
) -> Result<(Vec<OsString>, StubGuard), SandboxError> {
    let mut argv = base_args();

    let mut binds: BTreeMap<PathBuf, BindSource> = BTreeMap::new();
    collect_policy_binds(&mut binds, inputs.policy, trampoline);
    let guard = collect_worktree_guards(
        &mut binds,
        inputs.worktree,
        inputs.empty_ro_dir,
        inputs.canary_env_file,
    )?;
    for (source, dest) in inputs.read_only_files {
        binds.insert(
            dest.to_path_buf(),
            BindSource::ExactReadOnly(source.to_path_buf()),
        );
    }

    push_binds(&mut argv, binds);
    push_env_and_trampoline(&mut argv, trampoline, inputs, program, program_args);
    Ok((argv, guard))
}

/// The namespace switches every launch starts with: everything unshared,
/// killed with its parent, a new session, an empty environment, and its own
/// `/dev` and `/proc`.
pub(crate) fn base_args() -> Vec<OsString> {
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
pub(crate) fn push_binds(argv: &mut Vec<OsString>, binds: BTreeMap<PathBuf, BindSource>) {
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

pub(crate) fn collect_policy_binds(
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

fn collect_worktree_guards(
    binds: &mut BTreeMap<PathBuf, BindSource>,
    worktree: &Path,
    empty_ro_dir: &Path,
    canary_env_file: Option<&Path>,
) -> Result<StubGuard, SandboxError> {
    let mut guard = StubGuard::default();
    let dot_git = worktree.join(WORKTREE_DOT_GIT);
    if check_not_symlink(worktree, &dot_git)? {
        binds.insert(dot_git.clone(), BindSource::ExactReadOnly(dot_git));
    } else {
        guard.push_absent_file(dot_git.clone());
        binds.insert(dot_git, BindSource::ExactReadOnly(PathBuf::from(DEV_NULL)));
    }
    for rel in PROTECTED_WORKTREE_DIRS {
        let dest = worktree.join(rel);
        if check_not_symlink(worktree, &dest)? {
            binds.insert(dest.clone(), BindSource::ExactReadOnly(dest));
        } else {
            guard.push_absent_dir(dest.clone());
            binds.insert(dest, BindSource::ExactReadOnly(empty_ro_dir.to_path_buf()));
        }
    }
    for rel in PROTECTED_WORKTREE_FILES {
        let dest = worktree.join(rel);
        if check_not_symlink(worktree, &dest)? {
            binds.insert(dest.clone(), BindSource::ExactReadOnly(dest));
        } else {
            guard.push_absent_file(dest.clone());
            binds.insert(dest, BindSource::ExactReadOnly(PathBuf::from(DEV_NULL)));
        }
    }
    collect_dot_env_guards(binds, &mut guard, worktree, empty_ro_dir, canary_env_file)?;
    Ok(guard)
}

fn collect_dot_env_guards(
    binds: &mut BTreeMap<PathBuf, BindSource>,
    guard: &mut StubGuard,
    worktree: &Path,
    empty_ro_dir: &Path,
    canary_env_file: Option<&Path>,
) -> Result<(), SandboxError> {
    let dot_env = worktree.join(WORKTREE_DOT_ENV);
    if let Some(canary) = canary_env_file {
        if check_not_symlink(worktree, &dot_env)? {
            binds.insert(dot_env, BindSource::ExactReadOnly(canary.to_path_buf()));
        } else {
            guard.push_absent_file(dot_env.clone());
            binds.insert(dot_env, BindSource::ExactReadOnly(canary.to_path_buf()));
        }
    } else if check_not_symlink(worktree, &dot_env)? {
        binds.insert(dot_env, BindSource::ExactReadOnly(PathBuf::from(DEV_NULL)));
    }
    let entries = match fs::read_dir(worktree) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(SandboxError::Io(err)),
    };
    for entry in entries {
        let entry = entry.map_err(SandboxError::Io)?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(suffix) = name.strip_prefix(DOT_ENV_VARIANT_PREFIX) else {
            continue;
        };
        if ALLOWED_ENV_TEMPLATE_SUFFIXES
            .iter()
            .any(|allowed| suffix.eq_ignore_ascii_case(allowed))
        {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(SandboxError::Io)?;
        if meta.file_type().is_symlink() {
            return Err(SandboxError::PathEscape(PathEscapeError::EscapesRoot {
                candidate: path,
                root: worktree.to_path_buf(),
            }));
        }
        let source = if meta.file_type().is_dir() {
            empty_ro_dir.to_path_buf()
        } else {
            PathBuf::from(DEV_NULL)
        };
        binds.insert(path, BindSource::ExactReadOnly(source));
    }
    Ok(())
}

fn check_not_symlink(worktree: &Path, candidate: &Path) -> Result<bool, SandboxError> {
    match fs::symlink_metadata(candidate) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(SandboxError::PathEscape(PathEscapeError::EscapesRoot {
                candidate: candidate.to_path_buf(),
                root: worktree.to_path_buf(),
            }))
        }
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(SandboxError::Io(err)),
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
        BindSource::ExactReadOnly(src) => {
            argv.push(OsString::from(BWRAP_RO_BIND));
            argv.push(src.into_os_string());
            argv.push(dest.into_os_string());
        }
    }
}

fn push_env_and_trampoline(
    argv: &mut Vec<OsString>,
    trampoline: &Path,
    inputs: &LaunchInputs<'_>,
    program: &OsStr,
    program_args: &[OsString],
) {
    argv.push(OsString::from(BWRAP_CHDIR));
    argv.push(inputs.worktree.as_os_str().to_owned());
    if let Some(path) = inputs.path_var {
        argv.extend([
            OsString::from(BWRAP_SETENV),
            OsString::from("PATH"),
            path.to_owned(),
        ]);
    }
    argv.extend([
        OsString::from(BWRAP_SETENV),
        OsString::from("TMPDIR"),
        inputs.tmp_dir.as_os_str().to_owned(),
    ]);
    argv.extend([
        OsString::from(BWRAP_SETENV),
        OsString::from("GIT_CONFIG_GLOBAL"),
        OsString::from(NO_GLOBAL_CONFIG),
    ]);
    if let Some(target_dir) = inputs.cargo_target_dir {
        argv.extend([
            OsString::from(BWRAP_SETENV),
            OsString::from("CARGO_TARGET_DIR"),
            target_dir.as_os_str().to_owned(),
        ]);
    }
    for (key, val) in inputs.extra_env {
        argv.extend([
            OsString::from(BWRAP_SETENV),
            OsString::from(key),
            OsString::from(val),
        ]);
    }
    argv.push(OsString::from(BWRAP_SEPARATOR));
    argv.push(trampoline.as_os_str().to_owned());
    argv.push(OsString::from(SANDBOX_EXEC_ARG));
    argv.extend(inputs.policy.to_args());
    argv.push(program.to_owned());
    argv.extend(program_args.iter().cloned());
}

#[cfg(test)]
pub(crate) fn collect_worktree_guards_for_test(
    worktree: &Path,
    empty_ro_dir: &Path,
    canary_env_file: Option<&Path>,
) -> Result<StubGuard, SandboxError> {
    collect_worktree_guards(
        &mut BTreeMap::new(),
        worktree,
        empty_ro_dir,
        canary_env_file,
    )
}
