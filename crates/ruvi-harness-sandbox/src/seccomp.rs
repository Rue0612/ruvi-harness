//! The system calls a zone refuses (decision 0011): a short deny list of
//! kernel features that builds, language servers and agents do not need.
//!
//! Three small filters, because each one has a single error to answer with.
//! The error is the one an ordinary kernel without that feature gives, so
//! programs take their usual way around it.

use std::collections::BTreeMap;

use libc::c_long;
use seccompiler::{
    BackendError, BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition,
    SeccompFilter, SeccompRule, TargetArch,
};

/// Refused whatever their arguments, as if the kernel did not have them.
/// `clone3` is here because its flags are out of a filter's reach; the C
/// library then uses `clone`, whose flags [`namespaces_and_mounts`] checks.
const ABSENT: [c_long; 10] = [
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_keyctl,
    libc::SYS_perf_event_open,
    libc::SYS_userfaultfd,
    libc::SYS_bpf,
    libc::SYS_clone3,
];
/// Refused whatever their arguments, as not permitted.
const FORBIDDEN: [c_long; 11] = [
    libc::SYS_setns,
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_pivot_root,
    libc::SYS_open_tree,
    libc::SYS_move_mount,
    libc::SYS_fsopen,
    libc::SYS_fsconfig,
    libc::SYS_fsmount,
    libc::SYS_fspick,
    libc::SYS_mount_setattr,
];
/// The only socket families a zone has. Netlink lists network interfaces.
const SOCKET_FAMILIES: [libc::c_int; 4] = [
    libc::AF_UNIX,
    libc::AF_INET,
    libc::AF_INET6,
    libc::AF_NETLINK,
];
/// On `x86_64` the kernel may accept every call under a second number, its
/// first one with this bit set (the x32 interface).
#[cfg(target_arch = "x86_64")]
const X32_BIT: c_long = 0x4000_0000;
/// `setsockopt` has a number of its own there.
#[cfg(target_arch = "x86_64")]
const X32_SETSOCKOPT: c_long = X32_BIT + 541;

type Rules = BTreeMap<c_long, Vec<SeccompRule>>;

/// Applies the filters to this process and everything it starts, for good.
/// Fails when the kernel or the processor is not supported: a zone never
/// runs without them.
pub(crate) fn apply() -> Result<(), String> {
    let explain = |e: &dyn std::fmt::Display| format!("cannot filter system calls: {e}");
    for filter in filters().map_err(|e| explain(&e))? {
        seccompiler::apply_filter(&filter).map_err(|e| explain(&e))?;
    }
    Ok(())
}

fn filters() -> Result<Vec<BpfProgram>, BackendError> {
    let arch = TargetArch::try_from(std::env::consts::ARCH)?;
    [
        (libc::ENOSYS, always(&ABSENT)),
        (libc::EPERM, namespaces_and_mounts()?),
        (libc::EAFNOSUPPORT, socket_families()?),
    ]
    .into_iter()
    .map(|(error, rules)| {
        SeccompFilter::new(
            with_x32(rules),
            SeccompAction::Allow,
            SeccompAction::Errno(error.unsigned_abs()),
            arch,
        )?
        .try_into()
    })
    .collect()
}

/// An empty rule list matches every use of a call.
fn always(calls: &[c_long]) -> Rules {
    calls.iter().map(|call| (*call, Vec::new())).collect()
}

/// [`FORBIDDEN`], new user namespaces, and kernel TLS, which shares the error.
fn namespaces_and_mounts() -> Result<Rules, BackendError> {
    let new_user = u64::from(libc::CLONE_NEWUSER.unsigned_abs());
    let mut rules = always(&FORBIDDEN);
    for call in [libc::SYS_clone, libc::SYS_unshare] {
        let flag = argument(0, SeccompCmpOp::MaskedEq(new_user), new_user)?;
        rules.insert(call, vec![SeccompRule::new(vec![flag])?]);
    }
    let kernel_tls = vec![equals(1, libc::IPPROTO_TCP)?, equals(2, libc::TCP_ULP)?];
    rules.insert(libc::SYS_setsockopt, vec![SeccompRule::new(kernel_tls)?]);
    Ok(rules)
}

fn socket_families() -> Result<Rules, BackendError> {
    let mut rules = Rules::new();
    for call in [libc::SYS_socket, libc::SYS_socketpair] {
        let other_family = SOCKET_FAMILIES
            .iter()
            .map(|family| argument(0, SeccompCmpOp::Ne, u64::from(family.unsigned_abs())))
            .collect::<Result<_, _>>()?;
        rules.insert(call, vec![SeccompRule::new(other_family)?]);
    }
    Ok(rules)
}

fn equals(index: u8, value: libc::c_int) -> Result<SeccompCondition, BackendError> {
    argument(index, SeccompCmpOp::Eq, u64::from(value.unsigned_abs()))
}

/// A condition on the low 32 bits of an argument, all that the kernel reads of
/// the arguments used here.
fn argument(
    index: u8,
    operator: SeccompCmpOp,
    value: u64,
) -> Result<SeccompCondition, BackendError> {
    SeccompCondition::new(index, SeccompCmpArgLen::Dword, operator, value)
}

/// `rules` for the second number of each call too.
#[cfg(target_arch = "x86_64")]
fn with_x32(mut rules: Rules) -> Rules {
    let second: Vec<_> = rules
        .iter()
        .map(|(call, rule)| {
            let number = if *call == libc::SYS_setsockopt {
                X32_SETSOCKOPT
            } else {
                call | X32_BIT
            };
            (number, rule.clone())
        })
        .collect();
    rules.extend(second);
    rules
}

#[cfg(not(target_arch = "x86_64"))]
fn with_x32(rules: Rules) -> Rules {
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel takes at most this many instructions per filter.
    const MAX_INSTRUCTIONS: usize = 4096;

    #[test]
    fn the_filters_build_for_this_processor() {
        let filters = filters().unwrap();
        assert_eq!(filters.len(), 3);
        for filter in &filters {
            assert!(!filter.is_empty() && filter.len() < MAX_INSTRUCTIONS);
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn every_call_is_refused_under_its_second_number_too() {
        for rules in [
            always(&ABSENT),
            namespaces_and_mounts().unwrap(),
            socket_families().unwrap(),
        ] {
            let both = with_x32(rules.clone());
            assert_eq!(both.len(), 2 * rules.len());
            let second = both.keys().filter(|call| **call & X32_BIT != 0).count();
            assert_eq!(second, rules.len());
        }
        let both = with_x32(namespaces_and_mounts().unwrap());
        assert!(both.contains_key(&X32_SETSOCKOPT));
    }
}
