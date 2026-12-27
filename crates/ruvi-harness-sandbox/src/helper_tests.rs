//! Tests for helper launch arguments.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::SANDBOX_EXEC_ARG;
use crate::helper::{HelperSpec, helper_bwrap_args};
use crate::policy::{ResourceLimits, SandboxPolicy};

fn strings(argv: &[OsString]) -> Vec<String> {
    argv.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn helper_gets_its_policy_mounts_and_nothing_else() {
    // Verifies the namespace switches, read-only mounts for read paths
    // (nested ones folded into their parent), a writable mount only for
    // write paths, the working directory, the named environment alone, and
    // the trampoline running the program under the same policy.
    let policy = SandboxPolicy {
        read: vec![
            PathBuf::from("/usr"),
            PathBuf::from("/usr/lib"),
            PathBuf::from("/repo/objects"),
        ],
        write: vec![PathBuf::from("/dev/null"), PathBuf::from("/scratch")],
        execute: vec![PathBuf::from("/usr/bin/git")],
        network: false,
        proxy_socket: None,
        callback_socket: None,
        limits: ResourceLimits::default(),
    };
    let spec = HelperSpec {
        policy: &policy,
        working_dir: Path::new("/repo/objects"),
        env: &[("LC_ALL", "C")],
    };
    let argv = strings(&helper_bwrap_args(
        Path::new("/opt/harness/ruvi-harnessd"),
        &spec,
        "/usr/bin/git".as_ref(),
        &[OsString::from("version")],
    ));
    let text = argv.join(" ");
    assert!(text.starts_with(
        "--unshare-all --die-with-parent --new-session --clearenv --dev /dev --proc /proc "
    ));
    assert!(!text.contains("--share-net"));
    assert!(text.contains("--ro-bind-try /usr /usr"));
    assert!(!text.contains("/usr/lib /usr/lib"), "{text}");
    assert!(text.contains("--ro-bind-try /repo/objects /repo/objects"));
    assert!(text.contains("--bind-try /scratch /scratch"));
    assert!(!text.contains("--bind-try /dev/null"), "{text}");
    assert!(text.contains("--ro-bind-try /opt/harness/ruvi-harnessd /opt/harness/ruvi-harnessd"));
    assert!(text.contains("--chdir /repo/objects --setenv LC_ALL C -- "));
    assert_eq!(text.matches("--setenv").count(), 1);
    let tail = format!("-- /opt/harness/ruvi-harnessd {SANDBOX_EXEC_ARG} ");
    let after = text.split_once(&tail).expect("trampoline").1;
    assert!(after.ends_with("/usr/bin/git version"), "{after}");
    assert_eq!(
        after.trim_end_matches("/usr/bin/git version").trim_end(),
        strings(&policy.to_args()).join(" ")
    );
}
