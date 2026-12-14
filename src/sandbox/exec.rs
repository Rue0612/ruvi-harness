//! `ruvi-harness sandbox-exec [rules] -- program args`: the agent trampoline.
//!
//! The harness starts each agent through this mode of its own program. The
//! trampoline applies the rules to itself (Landlock; they are inherited and
//! cannot be lifted), writes one report line on stderr, and then replaces
//! itself with the program (`exec`), which keeps the rules.

use std::ffi::OsString;

use super::{REPORT_PREFIX, SANDBOX_FAILURE_EXIT, SandboxPolicy};

/// Runs the trampoline with the arguments after `sandbox-exec`. Returns only
/// on failure (the program replaces this process), with the exit code.
#[must_use]
pub fn run(args: impl IntoIterator<Item = OsString>) -> i32 {
    let command = match SandboxPolicy::parse_args(args) {
        Ok(command) => command,
        Err(err) => return fail(&err.to_string()),
    };
    run_command(&command)
}

#[cfg(target_os = "linux")]
fn run_command(command: &super::SandboxedCommand) -> i32 {
    match super::landlock::apply(&command.policy) {
        Ok(abi) => eprintln!("{REPORT_PREFIX} landlock abi {abi}"),
        Err(reason) => return fail(&reason),
    }
    let err = super::landlock::exec(&command.program, &command.args);
    fail(&format!(
        "cannot run {}: {err}",
        command.program.to_string_lossy()
    ))
}

/// No agent sandbox on this system yet: refuse rather than run the agent
/// unconfined (Ruvi's plugin sandbox is Linux-only too, decision 0006).
#[cfg(not(target_os = "linux"))]
fn run_command(_command: &super::SandboxedCommand) -> i32 {
    fail("the agent sandbox is only available on Linux (use WSL on Windows)")
}

fn fail(reason: &str) -> i32 {
    eprintln!("{REPORT_PREFIX} error: {reason}");
    SANDBOX_FAILURE_EXIT
}
