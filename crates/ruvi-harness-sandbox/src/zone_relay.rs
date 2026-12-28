//! `zone-relay --proxy-socket S [--callback-socket C] -- program args`: stands
//! between an agent and its proxy, inside the agent's sandbox.
//!
//! The sandbox has a network of its own that leads nowhere. The relay listens
//! on one of its ports and passes what comes there to the proxy's socket. The
//! program finds that port through the usual proxy variables
//! ([`PROXY_ENV_VARS`]). Before it starts the program, the relay gives up what
//! it needed itself, for both: every other port, and making Unix sockets.

use std::ffi::OsString;
use std::mem::ManuallyDrop;
use std::net::TcpListener;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, ExitStatus};

use landlock::{
    ABI, Access, AccessFs, AccessNet, NetPort, Ruleset, RulesetAttr, RulesetCreatedAttr,
    RulesetStatus,
};

use crate::egress_bridge::{LOOPBACK_ANY_PORT, LoopbackNetBridge};
use crate::{
    CALLBACK_SOCKET_FLAG, PROGRAM_SEPARATOR, PROXY_ENV_VARS, PROXY_SOCKET_FLAG, REPORT_PREFIX,
    SANDBOX_FAILURE_EXIT,
};

/// Newest Landlock version these rules were written and tested for. An older
/// kernel gets what it supports.
const TARGET_ABI: ABI = ABI::V6;
/// Shell convention for the exit status of a program killed by a signal.
const SIGNAL_EXIT_BASE: i32 = 128;
/// Scheme of the proxy URL handed to the program.
const PROXY_URL_SCHEME: &str = "http://";

/// What to relay, and for whom.
#[derive(Debug, PartialEq, Eq)]
struct Relay {
    proxy: PathBuf,
    callback: Option<PathBuf>,
    program: OsString,
    args: Vec<OsString>,
}

/// Runs the relay with the arguments after `zone-relay`, and answers the
/// program's exit code.
#[must_use]
pub fn run(args: impl IntoIterator<Item = OsString>) -> i32 {
    let ran = parse(args).and_then(|relay| relay.run());
    ran.unwrap_or_else(|reason| {
        eprintln!("{REPORT_PREFIX} error: {reason}");
        SANDBOX_FAILURE_EXIT
    })
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Relay, String> {
    let mut args = args.into_iter();
    let (mut proxy, mut callback) = (None, None);
    loop {
        let Some(arg) = args.next() else {
            return Err("no program to run".to_owned());
        };
        let path = match arg.to_str() {
            Some(PROXY_SOCKET_FLAG) => &mut proxy,
            Some(CALLBACK_SOCKET_FLAG) => &mut callback,
            Some(PROGRAM_SEPARATOR) => break,
            _ => return Err(format!("unknown option {}", arg.to_string_lossy())),
        };
        *path = Some(PathBuf::from(args.next().ok_or("an option has no path")?));
    }
    Ok(Relay {
        proxy: proxy.ok_or("no proxy to relay to")?,
        callback,
        program: args.next().ok_or("no program to run")?,
        args: args.collect(),
    })
}

impl Relay {
    fn run(&self) -> Result<i32, String> {
        let listener = TcpListener::bind(LOOPBACK_ANY_PORT)
            .map_err(|e| format!("cannot bind the proxy relay: {e}"))?;
        let address = listener
            .local_addr()
            .map_err(|e| format!("cannot read the proxy relay address: {e}"))?;
        let callback = self.callback.as_deref().map(crate::unix_socket::bind);
        let callback = callback
            .transpose()
            .map_err(|e| format!("cannot bind the callback socket: {e}"))?;
        // A sign-in listens on ports of its own, which the callback reaches.
        let only_port = callback.is_none().then_some(address.port());
        give_up(only_port).map_err(|e| format!("cannot confine the program: {e}"))?;
        // Never dropped: its drop wakes the accept loop by connecting to the
        // relay's port, and the process ends right after the program anyway.
        let _relay = ManuallyDrop::new(
            LoopbackNetBridge::from_listener(listener, &self.proxy)
                .map_err(|e| format!("cannot start the proxy relay: {e}"))?,
        );
        if let Some(listener) = callback {
            crate::callback_zone::serve(listener);
        }
        let url = format!("{PROXY_URL_SCHEME}{address}");
        #[expect(clippy::disallowed_methods, reason = "already inside the sandbox")]
        let mut child = Command::new(&self.program);
        child.args(&self.args);
        child.envs(PROXY_ENV_VARS.iter().map(|name| (name, &url)));
        let status = child
            .status()
            .map_err(|e| format!("cannot run {}: {e}", self.program.to_string_lossy()))?;
        Ok(exit_code(status))
    }
}

/// Refuses, from here on and in every program started later, new Unix sockets
/// in the file system, and with `only_port` every other TCP port. The sandbox
/// around decides everything else.
fn give_up(only_port: Option<u16>) -> Result<(), String> {
    let text = |error: &dyn std::fmt::Display| error.to_string();
    let mut rules = Ruleset::default()
        .handle_access(AccessFs::MakeSock)
        .map_err(|e| text(&e))?;
    if only_port.is_some() {
        rules = rules
            .handle_access(AccessNet::from_all(TARGET_ABI))
            .map_err(|e| text(&e))?;
    }
    let mut rules = rules.create().map_err(|e| text(&e))?;
    if let Some(port) = only_port {
        rules = rules
            .add_rule(NetPort::new(port, AccessNet::ConnectTcp))
            .map_err(|e| text(&e))?;
    }
    match rules.restrict_self().map_err(|e| text(&e))?.ruleset {
        RulesetStatus::NotEnforced => Err("Landlock is not available".to_owned()),
        _ => Ok(()),
    }
}

fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| SIGNAL_EXIT_BASE + signal))
        .unwrap_or(SANDBOX_FAILURE_EXIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Relay, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn the_arguments_name_the_sockets_and_the_program() {
        let relay = read(&[
            "--proxy-socket",
            "/p",
            "--callback-socket",
            "/c",
            "--",
            "a",
            "--",
        ]);
        let relay = relay.unwrap();
        assert_eq!(relay.proxy, PathBuf::from("/p"));
        assert_eq!(relay.callback, Some(PathBuf::from("/c")));
        assert_eq!((relay.program, relay.args), ("a".into(), vec!["--".into()]));
    }

    #[test]
    fn nothing_runs_without_a_proxy_or_with_an_unknown_option() {
        for args in [
            &["--", "a"][..],
            &["--proxy-socket", "/p", "--"],
            &["--proxy-socket"],
            &["--proxy-socket", "/p", "--network", "--", "a"],
            &["--proxy-socket", "/p"],
        ] {
            assert!(read(args).is_err(), "{args:?}");
        }
    }
}
