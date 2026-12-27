//! The host's `bwrap` and the namespace options it accepts. Only the place
//! that makes sandboxes uses it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::REPORT_PREFIX;
use crate::bwrap::BUBBLEWRAP_PROGRAM;
use crate::bwrap_exec::find_executable;

/// No user namespaces inside a zone, as in Ruvi's plugin sandbox. The first
/// option is what the second one needs.
const NO_USER_NAMESPACES: [&str; 2] = ["--unshare-user", "--disable-userns"];
/// A sandbox that runs `bwrap --version` and nothing else.
const TRIAL_SANDBOX: [&str; 5] = ["--unshare-all", "--ro-bind", "/", "/", "--"];

/// An installed `bwrap`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Bubblewrap {
    path: PathBuf,
    blocks_user_namespaces: bool,
}

impl Bubblewrap {
    /// The `bwrap` in the directories of `path_var`. Runs it once to learn
    /// whether it can forbid user namespaces: releases before 0.8 and setuid
    /// builds cannot. Those still run the zones, without this one protection
    /// and with a line in the log.
    #[must_use]
    pub(crate) fn find(path_var: Option<&OsStr>) -> Option<Self> {
        let path = find_executable(BUBBLEWRAP_PROGRAM, path_var)?;
        // Dropped only when it is the option that fails: a `bwrap` that does
        // not work, or could not be tried, keeps it and reports its own error
        // at the launch.
        let refuses_option = matches!(works(&path, &NO_USER_NAMESPACES), Ok(false))
            && matches!(works(&path, &[]), Ok(true));
        if refuses_option {
            eprintln!(
                "{REPORT_PREFIX} {} cannot forbid user namespaces inside the zones; \
                 use bubblewrap 0.8 or newer, not setuid",
                path.display()
            );
        }
        Some(Self {
            path,
            blocks_user_namespaces: !refuses_option,
        })
    }

    /// The command of a new sandbox; the caller appends the other options and
    /// the program. `bwrap` gets nothing of this process: neither its
    /// environment nor the directory it runs in.
    #[must_use]
    pub(crate) fn command(&self) -> Command {
        let mut command = clean(&self.path);
        if self.blocks_user_namespaces {
            command.args(NO_USER_NAMESPACES);
        }
        command
    }
}

/// `bwrap` with an empty environment, in `/`.
fn clean(bwrap: &Path) -> Command {
    #[expect(clippy::disallowed_methods, reason = "this is what makes a sandbox")]
    let mut command = Command::new(bwrap);
    command.env_clear().current_dir("/");
    command
}

/// Whether a trial sandbox runs; an error when `bwrap` itself cannot start.
fn works(bwrap: &Path, options: &[&str]) -> std::io::Result<bool> {
    clean(bwrap)
        .args(options)
        .args(TRIAL_SANDBOX)
        .arg(bwrap)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .map(|output| output.status.success())
}

#[cfg(all(test, unix))]
#[path = "bubblewrap_tests.rs"]
mod tests;
