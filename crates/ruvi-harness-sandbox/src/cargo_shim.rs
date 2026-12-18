//! Classification policy of the Zone A `cargo` command shim (Wave 1.2,
//! `docs/command-shims-design.md` §3).
//!
//! [`classify_cargo`] is a pure decision function, like
//! [`crate::git_shim::classify_git`]: it never spawns a process or touches the
//! file system. The daemon runs `cargo` in Zone C (offline) only when it
//! returns [`CargoShimDecision::Run`], and then with exactly the returned
//! arguments.
//!
//! The policy fails closed: an allow-list of check, test and lint
//! subcommands, no global options or toolchain overrides, and no option that
//! changes where cargo reads its configuration or writes its output. A
//! forbidden command is never rewritten into another one; the agent gets one
//! fixed line naming the alternative, so no agent-controlled text is echoed.

/// Subcommands the shim runs for real, in Zone C.
///
/// `build` is left out: the console broker's Tier 1 rule (`console.rs`) runs
/// `check`, `test`, `clippy` and `fmt` silently but asks before a `build`.
pub const CARGO_SHIM_ALLOWED_SUBCOMMANDS: &[&str] = &["check", "clippy", "fmt", "test"];

/// Subcommands whose compiler messages are requested as JSON, so the daemon
/// can compact them with `collective::compact::cargo`.
pub const CARGO_SHIM_JSON_SUBCOMMANDS: &[&str] = &["check", "clippy"];

/// Subcommands that need the network or change files outside the build; they
/// get their own deny message.
pub const CARGO_SHIM_NETWORK_SUBCOMMANDS: &[&str] = &[
    "add",
    "fetch",
    "generate-lockfile",
    "init",
    "install",
    "login",
    "logout",
    "new",
    "owner",
    "package",
    "publish",
    "remove",
    "search",
    "uninstall",
    "update",
    "vendor",
    "yank",
];

/// Inserted after every allowed subcommand but `fmt`: Zone C has no network.
pub const CARGO_SHIM_OFFLINE_ARG: &str = "--offline";
/// Inserted after every [`CARGO_SHIM_JSON_SUBCOMMANDS`] subcommand.
pub const CARGO_SHIM_JSON_ARG: &str = "--message-format=json";
/// The `fmt` subcommand, which only checks: it never rewrites files here.
const FMT_SUBCOMMAND: &str = "fmt";
/// The flag `fmt` must carry.
const FMT_CHECK_ARG: &str = "--check";
/// The `test` subcommand, whose output is libtest text.
const TEST_SUBCOMMAND: &str = "test";

/// Long options that change where cargo reads configuration, which toolchain
/// or manifest it uses, or where and how it writes output (the daemon sets
/// those itself). Matched on the name before any `=value`.
const FORBIDDEN_LONG_OPTIONS: &[&str] = &[
    "--config",
    "--manifest-path",
    "--message-format",
    "--target-dir",
    "--artifact-dir",
    "--out-dir",
    "--unit-graph",
    "--timings",
];
/// Short option enabling unstable flags (`-Z name`, `-Zname`).
const UNSTABLE_SHORT_OPTION: char = 'Z';
/// Prefix of a toolchain override (`cargo +nightly ...`).
const TOOLCHAIN_PREFIX: char = '+';
/// Separates cargo's options from the test or lint harness's.
const OPTIONS_END: &str = "--";
/// Prefix of every long option.
const LONG_OPTION_PREFIX: &str = "--";
/// Prefix of every option.
const OPTION_PREFIX: char = '-';
/// Separates a long option name from its attached value.
const OPTION_VALUE_SEPARATOR: char = '=';

/// Deny message: the subcommand needs the network or changes files.
pub const DENY_NETWORK: &str = "this cargo command needs the network or changes files outside the build and is not available to agents";
/// Deny message: the subcommand is not on the allow-list.
pub const DENY_UNKNOWN: &str =
    "unsupported cargo subcommand; use check, test, clippy or fmt --check";
/// Deny message: no subcommand was given.
pub const DENY_EMPTY: &str = "no cargo subcommand given; use check, test, clippy or fmt --check";
/// Deny message: an option or toolchain precedes the subcommand.
pub const DENY_GLOBAL_OPTION: &str = "cargo global options and toolchain overrides are not available to agents; put the subcommand first";
/// Deny message: an option changes configuration, toolchain or output paths.
pub const DENY_UNSAFE_ARG: &str =
    "this cargo option changes configuration or output paths and is not available to agents";
/// Deny message: `fmt` without `--check`.
pub const DENY_FMT_WRITE: &str =
    "cargo fmt is available only as cargo fmt --check; edit the files yourself";
/// Deny message: an argument contains a NUL byte.
pub const DENY_NUL: &str = "cargo arguments must not contain NUL bytes";

/// How the daemon should compact the command's output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CargoOutputKind {
    /// JSON compiler messages on stdout (`check`, `clippy`).
    CompilerJson,
    /// libtest text (`test`).
    TestText,
    /// Plain text (`fmt --check`).
    Plain,
}

/// Outcome of [`classify_cargo`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CargoShimDecision {
    /// Run `cargo` in Zone C with exactly these arguments (the leading `cargo`
    /// is not part of them).
    Run {
        /// Full argument vector for `cargo`.
        args: Vec<String>,
        /// How to compact the output.
        output: CargoOutputKind,
    },
    /// Refuse; show the agent this fixed line and run nothing.
    Deny {
        /// Fixed one-line message naming the alternative.
        message: &'static str,
    },
}

/// Classifies one `cargo` invocation of an agent. `argv` excludes the leading
/// `cargo`.
#[must_use]
pub fn classify_cargo(argv: &[&str]) -> CargoShimDecision {
    if argv.iter().any(|arg| arg.contains('\0')) {
        return deny(DENY_NUL);
    }
    let Some((&subcommand, rest)) = argv.split_first() else {
        return deny(DENY_EMPTY);
    };
    if subcommand.starts_with(OPTION_PREFIX) || subcommand.starts_with(TOOLCHAIN_PREFIX) {
        return deny(DENY_GLOBAL_OPTION);
    }
    if CARGO_SHIM_NETWORK_SUBCOMMANDS.contains(&subcommand) {
        return deny(DENY_NETWORK);
    }
    if !CARGO_SHIM_ALLOWED_SUBCOMMANDS.contains(&subcommand) {
        return deny(DENY_UNKNOWN);
    }
    let own_args = cargo_options(rest);
    if own_args.iter().any(|&arg| is_forbidden_option(arg)) {
        return deny(DENY_UNSAFE_ARG);
    }
    if subcommand == FMT_SUBCOMMAND {
        if !own_args.contains(&FMT_CHECK_ARG) {
            return deny(DENY_FMT_WRITE);
        }
        // rustfmt's own options (`--emit`, `--config-path`, ...) can write
        // files or read configuration from elsewhere.
        if own_args.len() < rest.len() {
            return deny(DENY_UNSAFE_ARG);
        }
    }
    let mut cargo_args = vec![subcommand.to_owned()];
    let output = if subcommand == FMT_SUBCOMMAND {
        CargoOutputKind::Plain
    } else {
        cargo_args.push(CARGO_SHIM_OFFLINE_ARG.to_owned());
        if CARGO_SHIM_JSON_SUBCOMMANDS.contains(&subcommand) {
            cargo_args.push(CARGO_SHIM_JSON_ARG.to_owned());
            CargoOutputKind::CompilerJson
        } else {
            debug_assert_eq!(subcommand, TEST_SUBCOMMAND);
            CargoOutputKind::TestText
        }
    };
    cargo_args.extend(rest.iter().map(|&a| a.to_owned()));
    CargoShimDecision::Run {
        args: cargo_args,
        output,
    }
}

const fn deny(message: &'static str) -> CargoShimDecision {
    CargoShimDecision::Deny { message }
}

/// The arguments cargo itself parses: everything before the first `--`.
fn cargo_options<'a>(args: &'a [&'a str]) -> &'a [&'a str] {
    let end = args
        .iter()
        .position(|&arg| arg == OPTIONS_END)
        .unwrap_or(args.len());
    &args[..end]
}

fn is_forbidden_option(arg: &str) -> bool {
    if let Some(long) = arg.strip_prefix(LONG_OPTION_PREFIX) {
        let name = long
            .split_once(OPTION_VALUE_SEPARATOR)
            .map_or(long, |(name, _)| name);
        return FORBIDDEN_LONG_OPTIONS
            .iter()
            .any(|forbidden| forbidden.strip_prefix(LONG_OPTION_PREFIX) == Some(name));
    }
    // A short-option cluster such as `-qZfoo` can carry `-Z`; values of short
    // options are agent text, so any `Z` in a cluster is refused.
    arg.strip_prefix(OPTION_PREFIX)
        .is_some_and(|cluster| cluster.contains(UNSTABLE_SHORT_OPTION))
}

#[cfg(test)]
#[path = "cargo_shim_tests.rs"]
mod tests;
