use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::bwrap_args;
use crate::SANDBOX_EXEC_ARG;
use crate::policy::ResourceLimits;
use crate::request::{Mount, Network, SandboxRequest};

const OWN_PROGRAM: &str = "/opt/harness/ruvi-harnessd";

fn git_request() -> SandboxRequest {
    let paths = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
    SandboxRequest {
        program: "/usr/bin/git".into(),
        args: vec!["version".into()],
        env: vec![("LC_ALL".into(), "C".into())],
        working_dir: "/repo/objects".into(),
        read: paths(&["/usr", "/usr/lib", "/repo/objects"]),
        write: paths(&["/dev/null", "/scratch"]),
        execute: paths(&["/usr/bin/git"]),
        mounts: std::collections::BTreeMap::new(),
        network: Network::None,
        limits: ResourceLimits::default(),
        clean_start: true,
    }
}

fn joined(args: &[OsString]) -> String {
    let args: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
    args.join(" ")
}

/// The namespace switches, read-only mounts for read paths (nested ones folded
/// into their parent), a writable mount only for write paths, the working
/// directory, the named environment alone, and the trampoline running the
/// program under the same rules.
#[test]
fn a_sandbox_gets_what_it_asked_for_and_nothing_else() {
    let request = git_request();
    let text = joined(&bwrap_args(Path::new(OWN_PROGRAM), &request));
    assert!(text.starts_with(
        "--unshare-all --die-with-parent --new-session --clearenv --dev /dev --proc /proc "
    ));
    assert!(!text.contains("--share-net"));
    assert!(text.contains("--ro-bind-try /usr /usr"));
    assert!(!text.contains("/usr/lib /usr/lib"), "{text}");
    assert!(text.contains("--ro-bind-try /repo/objects /repo/objects"));
    assert!(text.contains("--bind-try /scratch /scratch"));
    assert!(!text.contains("--bind-try /dev/null"), "{text}");
    assert!(text.contains(&format!("--ro-bind-try {OWN_PROGRAM} {OWN_PROGRAM}")));
    assert!(text.contains("--chdir /repo/objects --setenv LC_ALL C -- "));
    assert_eq!(text.matches("--setenv").count(), 1);
    let tail = format!("-- {OWN_PROGRAM} {SANDBOX_EXEC_ARG} ");
    let after = text.split_once(&tail).expect("trampoline").1;
    let rules = joined(&request.policy().to_args());
    assert_eq!(after, format!("{rules} /usr/bin/git version"));
}

/// What is asked to stand at a path wins over what is there outside, and is
/// mounted after the directory around it.
#[test]
fn a_mount_covers_the_path_it_stands_at() {
    let mut request = git_request();
    let (scratch, inner) = (PathBuf::from("/scratch"), PathBuf::from("/scratch/.git"));
    request.write.push(inner.clone());
    request.mounts.insert(inner, Mount::read_only("/link"));
    request.mounts.insert(scratch, Mount::writable("/other"));
    let text = joined(&bwrap_args(Path::new(OWN_PROGRAM), &request));
    assert!(text.contains("--bind /other /scratch "), "{text}");
    assert!(!text.contains("--bind-try /scratch"), "{text}");
    let at = |mount: &str| text.find(mount).expect(mount);
    assert!(at("--bind /other /scratch ") < at("--ro-bind /link /scratch/.git "));
}

/// No request can reach a network other than the proxy's.
#[test]
fn the_network_is_never_shared() {
    let mut request = git_request();
    request.network = Network::Proxy {
        socket: "/run/proxy.sock".into(),
        callback: None,
    };
    for network in [Network::None, request.network.clone()] {
        request.network = network;
        let args = bwrap_args(Path::new(OWN_PROGRAM), &request);
        assert!(args.iter().any(|arg| arg == "--unshare-all"));
        assert!(!args.iter().any(|arg| arg == "--share-net"));
        assert!(!args.iter().any(|arg| arg == crate::NETWORK_FLAG));
    }
}
