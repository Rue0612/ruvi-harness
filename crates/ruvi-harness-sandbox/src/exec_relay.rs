//! Zone A trampoline path: relay a loopback TCP port to the agent's egress
//! proxy socket, then run the program as a child that inherits the rules.
//!
//! Zone A has no network namespace of its own beyond `lo`, and Landlock
//! forbids every TCP bind and connect. The trampoline binds the relay port
//! first, applies Landlock with that one connect port allowed, and only then
//! starts the relay threads and the program, so everything runs confined. The
//! program finds the relay through the usual proxy variables
//! ([`PROXY_ENV_VARS`]).

use std::mem::ManuallyDrop;
use std::net::TcpListener;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus};

use crate::egress_bridge::{LOOPBACK_ANY_PORT, LoopbackNetBridge};
use crate::policy::SandboxedCommand;
use crate::{PROXY_ENV_VARS, REPORT_PREFIX, SANDBOX_FAILURE_EXIT};

/// Shell convention for the exit status of a program killed by a signal.
const SIGNAL_EXIT_BASE: i32 = 128;
/// Scheme of the proxy URL handed to the program.
const PROXY_URL_SCHEME: &str = "http://";

/// Runs `command` with its proxy relayed to `proxy_socket`. Answers the
/// program's exit status, or why it could not run.
pub(crate) fn run(command: &SandboxedCommand, proxy_socket: &Path) -> Result<i32, String> {
    let listener = TcpListener::bind(LOOPBACK_ANY_PORT)
        .map_err(|e| format!("cannot bind the proxy relay: {e}"))?;
    let relay_addr = listener
        .local_addr()
        .map_err(|e| format!("cannot read the proxy relay address: {e}"))?;
    // An agent's policy forbids making a socket, so this one comes first.
    let callback = command.policy.callback_socket.as_deref();
    let callback = callback
        .map(crate::unix_socket::bind)
        .transpose()
        .map_err(|e| format!("cannot bind the callback socket: {e}"))?;
    let abi = crate::landlock::apply(&command.policy, Some(relay_addr.port()))?;
    eprintln!("{REPORT_PREFIX} landlock abi {abi}, proxy relay {relay_addr}");
    // Never dropped: its drop wakes the accept loop by connecting to the relay
    // port, which Landlock may refuse, and the process exits right after the
    // program anyway, taking the relay threads with it.
    let _relay = ManuallyDrop::new(
        LoopbackNetBridge::from_listener(listener, proxy_socket)
            .map_err(|e| format!("cannot start the proxy relay: {e}"))?,
    );
    if let Some(listener) = callback {
        crate::callback::serve(listener);
    }

    let proxy_url = format!("{PROXY_URL_SCHEME}{relay_addr}");
    #[expect(clippy::disallowed_methods, reason = "already inside the sandbox")]
    let mut child = Command::new(&command.program);
    child.args(&command.args);
    for var in PROXY_ENV_VARS {
        child.env(var, &proxy_url);
    }
    let status = child
        .status()
        .map_err(|e| format!("cannot run {}: {e}", command.program.to_string_lossy()))?;
    Ok(exit_code(status))
}

fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| SIGNAL_EXIT_BASE + signal))
        .unwrap_or(SANDBOX_FAILURE_EXIT)
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    use super::{SIGNAL_EXIT_BASE, exit_code};

    /// `wait` status layout: exit code in the second byte, signal in the low bits.
    const EXIT_CODE_SHIFT: i32 = 8;
    const SIGKILL: i32 = 9;

    #[test]
    fn exit_codes_pass_through_and_signals_map_like_a_shell() {
        let exited = ExitStatus::from_raw(3 << EXIT_CODE_SHIFT);
        assert_eq!(exit_code(exited), 3);
        let killed = ExitStatus::from_raw(SIGKILL);
        assert_eq!(exit_code(killed), SIGNAL_EXIT_BASE + SIGKILL);
    }
}
