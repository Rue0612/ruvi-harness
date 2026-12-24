//! Classification policy of the Zone A `git` command shim (Wave 1.2,
//! `docs/memory-design.md` §8 "Command shims").
//!
//! [`classify_git`] is a pure decision function: it never spawns a process,
//! mounts anything or touches the file system. The shim runs `git` only when it
//! returns [`GitShimDecision::RunReadOnly`], and then with exactly the returned
//! arguments.
//!
//! The policy fails closed: an allow-list of read-only subcommands, no global
//! options (they can redirect git to another repository, configuration or
//! helper program), and no option that can run a program or write a file.
//!
//! A forbidden command is **never rewritten** into a different one. The agent
//! would believe it did something it did not; it gets one fixed line that names
//! the alternative instead. The deny messages are fixed strings, so no
//! agent-controlled text is echoed back.

/// Read-only subcommands the shim may run for real.
pub const GIT_SHIM_ALLOWED_SUBCOMMANDS: &[&str] = &[
    "status",
    "diff",
    "log",
    "show",
    "rev-parse",
    "ls-files",
    "blame",
];

/// Subcommands that print diffs or file contents and so can run external diff
/// and textconv programs configured in the (untrusted) repository. `blame`
/// runs textconv drivers from repository attributes and accepts both options.
pub const GIT_SHIM_DIFF_SUBCOMMANDS: &[&str] = &["diff", "log", "show", "blame"];

/// Subcommands that mutate the repository; they get their own deny message.
pub const GIT_SHIM_MUTATING_SUBCOMMANDS: &[&str] = &[
    "add",
    "am",
    "apply",
    "bisect",
    "branch",
    "checkout",
    "cherry-pick",
    "clean",
    "clone",
    "commit",
    "config",
    "fetch",
    "gc",
    "init",
    "merge",
    "mv",
    "notes",
    "pull",
    "push",
    "rebase",
    "reflog",
    "remote",
    "reset",
    "restore",
    "revert",
    "rm",
    "stash",
    "submodule",
    "switch",
    "tag",
    "update-ref",
    "worktree",
];

/// Arguments prepended to every allowed command, before the subcommand: no
/// `fsmonitor` program, no hooks, no external diff driver, no pager.
pub const GIT_SHIM_SAFETY_ARGS: &[&str] = &[
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "diff.external=",
    "--no-pager",
];

/// Arguments inserted right after a [`GIT_SHIM_DIFF_SUBCOMMANDS`] subcommand
/// (and so before any `--` pathspec separator).
pub const GIT_SHIM_DIFF_SAFETY_ARGS: &[&str] = &["--no-ext-diff", "--no-textconv"];

/// Long options that can run a program or write a file. An abbreviation of one
/// (git accepts unambiguous prefixes) is denied too.
const FORBIDDEN_LONG_OPTIONS: &[&str] = &[
    "--output",
    "--ext-diff",
    "--textconv",
    "--exec",
    "--upload-pack",
    "--receive-pack",
    "--exec-path",
    "--paginate",
];

/// Short option that sets configuration (`-c name=value`).
const FORBIDDEN_SHORT_OPTION: &str = "-c";
/// Separates options from paths; nothing after it is an option.
const OPTIONS_END: &str = "--";
/// Prefix of every long option.
const LONG_OPTION_PREFIX: &str = "--";
/// Prefix of every option.
const OPTION_PREFIX: char = '-';
/// Separates a long option name from its attached value.
const OPTION_VALUE_SEPARATOR: char = '=';

/// Deny message: the subcommand mutates the repository.
pub const DENY_MUTATING: &str = "this git command changes the repository and is not available to agents; the harness records your changes";
/// Deny message: the subcommand is not on the allow-list.
pub const DENY_UNKNOWN: &str =
    "unsupported git subcommand; use status, diff, log, show, rev-parse, ls-files or blame";
/// Deny message: no subcommand was given.
pub const DENY_EMPTY: &str =
    "no git subcommand given; use status, diff, log, show, rev-parse, ls-files or blame";
/// Deny message: an option precedes the subcommand.
pub const DENY_GLOBAL_OPTION: &str =
    "git global options are not available to agents; put the subcommand first";
/// Deny message: an option can run a program or write a file.
pub const DENY_UNSAFE_ARG: &str =
    "this git option can run programs or write files and is not available to agents";
/// Deny message: an argument contains a NUL byte.
pub const DENY_NUL: &str = "git arguments must not contain NUL bytes";

/// Outcome of [`classify_git`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitShimDecision {
    /// Run `git` for real with exactly these arguments (safety arguments
    /// included; the leading `git` is not part of them).
    RunReadOnly {
        /// Full argument vector for `git`.
        args: Vec<String>,
    },
    /// Refuse; show the agent this fixed line and run nothing.
    Deny {
        /// Fixed one-line message naming the alternative.
        message: &'static str,
    },
}

/// Classifies one `git` invocation of an agent. `argv` excludes the leading
/// `git`.
#[must_use]
pub fn classify_git(argv: &[&str]) -> GitShimDecision {
    if argv.iter().any(|arg| arg.contains('\0')) {
        return deny(DENY_NUL);
    }
    let Some((&subcommand, rest)) = argv.split_first() else {
        return deny(DENY_EMPTY);
    };
    if subcommand.starts_with(OPTION_PREFIX) {
        return deny(DENY_GLOBAL_OPTION);
    }
    if GIT_SHIM_MUTATING_SUBCOMMANDS.contains(&subcommand) {
        return deny(DENY_MUTATING);
    }
    if !GIT_SHIM_ALLOWED_SUBCOMMANDS.contains(&subcommand) {
        return deny(DENY_UNKNOWN);
    }
    if has_forbidden_option(rest) {
        return deny(DENY_UNSAFE_ARG);
    }
    let mut git_args: Vec<String> = GIT_SHIM_SAFETY_ARGS.iter().map(|&a| a.to_owned()).collect();
    git_args.push(subcommand.to_owned());
    if GIT_SHIM_DIFF_SUBCOMMANDS.contains(&subcommand) {
        git_args.extend(GIT_SHIM_DIFF_SAFETY_ARGS.iter().map(|&a| a.to_owned()));
    }
    git_args.extend(rest.iter().map(|&a| a.to_owned()));
    GitShimDecision::RunReadOnly { args: git_args }
}

const fn deny(message: &'static str) -> GitShimDecision {
    GitShimDecision::Deny { message }
}

/// Whether an option (before any `--`) can run a program or write a file.
fn has_forbidden_option(args: &[&str]) -> bool {
    args.iter()
        .take_while(|&&arg| arg != OPTIONS_END)
        .any(|&arg| is_forbidden_option(arg))
}

pub(crate) fn is_forbidden_option(arg: &str) -> bool {
    if arg.starts_with(FORBIDDEN_SHORT_OPTION) {
        return true;
    }
    if !arg.starts_with(LONG_OPTION_PREFIX) || arg == LONG_OPTION_PREFIX {
        return false;
    }
    let name = arg
        .split_once(OPTION_VALUE_SEPARATOR)
        .map_or(arg, |(name, _)| name);
    FORBIDDEN_LONG_OPTIONS
        .iter()
        .any(|forbidden| forbidden.starts_with(name))
}

#[cfg(test)]
#[path = "git_shim_tests.rs"]
mod tests;
