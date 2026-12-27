//! Landlock enforcement of a [`SandboxPolicy`] on Linux.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::Path;

use landlock::{
    ABI, Access, AccessFs, AccessNet, BitFlags, LandlockStatus, NetPort, PathBeneath, PathFd,
    Ruleset, RulesetAttr, RulesetCreated, RulesetCreatedAttr, Scope,
};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

use super::{ResourceLimits, SandboxPolicy};

/// Newest Landlock ABI these rules were written and tested for (the same as
/// Ruvi's plugin sandbox). Older kernels get what they support.
const TARGET_ABI: ABI = ABI::V6;
/// No core dumps: a crashing agent must not write its memory to disk.
const CORE_DUMP_LIMIT: u64 = 0;
/// Start of the error when the kernel enforces no Landlock rules.
pub const LANDLOCK_OFF: &str = "Landlock is not available, so the agent would not be confined";

/// Applies `policy` and the system call filter to this process for good. Answers the Landlock ABI the
/// kernel enforced. Fails when the kernel enforces nothing: an agent never
/// runs unconfined by surprise.
///
/// Without the network, `connect_port` is the one TCP port the process may
/// still connect to: the loopback relay of its egress proxy (Zone A). With a
/// callback socket no port is refused, since the zone's loopback is its own.
pub fn apply(policy: &SandboxPolicy, connect_port: Option<u16>) -> Result<u32, String> {
    apply_rlimits(&policy.limits)?;
    let all = AccessFs::from_all(TARGET_ABI);
    let execute: BitFlags<AccessFs> = AccessFs::Execute.into();
    let make_sock: BitFlags<AccessFs> = AccessFs::MakeSock.into();
    let read = AccessFs::from_read(TARGET_ABI) & !execute;
    // An agent never creates Unix sockets in the file system.
    let write = all & !execute & !make_sock;
    let mut ruleset = Ruleset::default()
        .handle_access(all)
        .map_err(|e| e.to_string())?
        .scope(Scope::from_all(TARGET_ABI))
        .map_err(|e| e.to_string())?;
    let some_ports = !policy.network && policy.callback_socket.is_none();
    if some_ports {
        ruleset = ruleset
            .handle_access(AccessNet::from_all(TARGET_ABI))
            .map_err(|e| e.to_string())?;
    }
    let mut created = ruleset.create().map_err(|e| e.to_string())?;
    if let (true, Some(port)) = (some_ports, connect_port) {
        created = created
            .add_rule(NetPort::new(port, AccessNet::ConnectTcp))
            .map_err(|e| format!("proxy port {port}: {e}"))?;
    }
    for (paths, access) in [
        (&policy.read, read),
        (&policy.write, write),
        (&policy.execute, execute),
    ] {
        for path in paths {
            created = allow(created, path, access)?;
        }
    }
    let status = created.restrict_self().map_err(|e| e.to_string())?;
    if !status.no_new_privs {
        return Err("cannot set no_new_privs".to_owned());
    }
    match status.landlock {
        LandlockStatus::Available { effective_abi, .. } => {
            super::seccomp::apply()?;
            Ok(effective_abi as u32)
        }
        _ => Err(format!(
            "{LANDLOCK_OFF} (Linux 5.13 or newer, with Landlock enabled)"
        )),
    }
}

/// Adds one allow rule. A path that cannot be opened is skipped: leaving out
/// an allow rule only takes access away.
fn allow(
    created: RulesetCreated,
    path: &Path,
    access: BitFlags<AccessFs>,
) -> Result<RulesetCreated, String> {
    let Ok(fd) = PathFd::new(path) else {
        return Ok(created);
    };
    // Directory-only rights on a file would make the kernel refuse the rule.
    let access = if path.is_dir() {
        access
    } else {
        access & AccessFs::from_file(TARGET_ABI)
    };
    if access.is_empty() {
        return Ok(created);
    }
    created
        .add_rule(PathBeneath::new(fd, access))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn apply_rlimits(limits: &ResourceLimits) -> Result<(), String> {
    set_capped_rlimit(Resource::Core, CORE_DUMP_LIMIT)?;
    for (resource, cap) in [
        (Resource::Cpu, limits.cpu_secs),
        (Resource::Fsize, limits.fsize_bytes),
        (Resource::Nofile, limits.nofile),
        (Resource::As, limits.address_space_bytes),
    ] {
        if let Some(cap) = cap {
            set_capped_rlimit(resource, cap)?;
        }
    }
    Ok(())
}

fn set_capped_rlimit(resource: Resource, cap: u64) -> Result<(), String> {
    let current = getrlimit(resource);
    // Never exceed the inherited hard limit (unprivileged processes cannot
    // raise hard rlimits, e.g. inside containers).
    let effective = current.maximum.map_or(cap, |max| max.min(cap));
    let limit = Rlimit {
        current: Some(effective),
        maximum: Some(effective),
    };
    setrlimit(resource, limit).map_err(|e| format!("cannot set resource limit: {e}"))
}

/// Replaces this process with the program. Returns only on failure.
pub fn exec(program: &OsString, args: &[OsString]) -> std::io::Error {
    #[expect(
        clippy::disallowed_methods,
        reason = "already confined, by this process"
    )]
    let mut command = std::process::Command::new(program);
    command.args(args).exec()
}
