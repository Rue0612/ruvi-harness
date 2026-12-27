use std::path::PathBuf;

use ruvi_harness_sandbox::{
    NO_GLOBAL_CONFIG, Network, REPORT_PREFIX, SANDBOX_FAILURE_EXIT, Sandboxes,
};

use super::classify_exit_code;
use crate::join::{
    DEFAULT_MAX_JOIN_BYTES, JoinError, LineMergeOutcome, MERGE_CPU_SECS, MergeFileSandbox,
};

#[test]
fn confined_merge_file_sandbox_enforces_ro_staging_env_and_arg_order() {
    let staging = PathBuf::from("/var/tmp/ruvi-staging-test");
    let git = PathBuf::from("/usr/bin/git");
    let sandbox = MergeFileSandbox {
        sandboxes: Sandboxes::new(PathBuf::from("/usr/local/bin/ruvi-harnessd"), None),
        git: git.clone(),
    };

    let sandbox = sandbox.command(&staging);
    let policy = sandbox.request();
    assert_eq!(policy.network, Network::None);
    assert_eq!(policy.working_dir, staging);
    assert!(policy.read.contains(&staging));
    assert!(!policy.write.contains(&staging));
    assert_eq!(policy.write, vec![PathBuf::from("/dev/null")]);
    assert_eq!(policy.execute.last(), Some(&git));
    assert_eq!(policy.limits.cpu_secs, Some(MERGE_CPU_SECS));

    let args: Vec<_> = policy
        .args
        .iter()
        .map(|arg| arg.to_string_lossy())
        .collect();
    assert!(!args.iter().any(|arg| arg.starts_with("--git-dir")));

    for (key, val) in [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG),
        ("GIT_ATTR_NOSYSTEM", "1"),
        ("GIT_CEILING_DIRECTORIES", "/var/tmp"),
        ("LC_ALL", "C"),
    ] {
        let var = (key.into(), val.into());
        assert!(policy.env.contains(&var), "{key} {val}: {:?}", policy.env);
    }

    assert!(
        args.windows(2)
            .any(|w| w[0] == "-c" && w[1] == "merge.conflictStyle=merge"),
        "missing -c merge.conflictStyle=merge in {args:?}"
    );

    let tail: Vec<&str> = args[args.len() - 7..].iter().map(AsRef::as_ref).collect();
    assert_eq!(
        tail,
        ["merge-file", "-p", "-q", "--", "current", "base", "other"]
    );
    assert_eq!(DEFAULT_MAX_JOIN_BYTES, 4 * 1024 * 1024);
}

#[test]
fn classify_exit_code_distinguishes_clean_conflict_and_sandbox_errors() {
    assert_eq!(
        classify_exit_code(Some(0), b"merged\n".to_vec(), "").unwrap(),
        LineMergeOutcome::Clean(b"merged\n".to_vec())
    );
    assert_eq!(
        classify_exit_code(
            Some(1),
            b"<<<<<<< current\n=======\n>>>>>>> other\n".to_vec(),
            "",
        )
        .unwrap(),
        LineMergeOutcome::Conflict
    );
    assert_eq!(
        classify_exit_code(
            Some(127),
            b"<<<<<<< current\n=======\n>>>>>>> other\n".to_vec(),
            "",
        )
        .unwrap(),
        LineMergeOutcome::Conflict
    );

    // Sandbox trampoline error (exit 125) MUST NOT be treated as LineConflict.
    let err = classify_exit_code(
        Some(SANDBOX_FAILURE_EXIT),
        Vec::new(),
        &format!("{REPORT_PREFIX} error: landlock unsupported"),
    )
    .unwrap_err();
    assert!(matches!(err, JoinError::MergeFailed { .. }));

    // bwrap failure (exit 1 with empty stdout) MUST NOT be treated as LineConflict.
    let err = classify_exit_code(Some(1), Vec::new(), "bwrap: uid map failed").unwrap_err();
    assert!(matches!(err, JoinError::MergeFailed { .. }));

    // Non-conflict stdout with exit 1 MUST NOT be treated as LineConflict.
    let err = classify_exit_code(Some(1), b"unexpected error text\n".to_vec(), "").unwrap_err();
    assert!(matches!(err, JoinError::MergeFailed { .. }));

    // Git fatal error (255) or signal (None) -> MergeFailed.
    assert!(matches!(
        classify_exit_code(Some(255), Vec::new(), "fatal: cannot open"),
        Err(JoinError::MergeFailed { .. })
    ));
    assert!(matches!(
        classify_exit_code(None, Vec::new(), ""),
        Err(JoinError::MergeFailed { .. })
    ));
}

#[test]
fn classify_exit_code_handles_125_conflicts_and_fails_closed_on_sandbox_errors() {
    // Legitimate 125-conflict git merge-file run with normal Landlock ABI stderr.
    assert_eq!(
        classify_exit_code(
            Some(SANDBOX_FAILURE_EXIT),
            b"<<<<<<< current\na\n=======\nb\n>>>>>>> other\n".to_vec(),
            &format!("{REPORT_PREFIX} landlock abi 3\n"),
        )
        .unwrap(),
        LineMergeOutcome::Conflict
    );

    // CRLF conflict markers on exit 125 are also recognized.
    assert_eq!(
        classify_exit_code(
            Some(SANDBOX_FAILURE_EXIT),
            b"line\r\n<<<<<<< current\r\na\r\n=======\r\nb\r\n>>>>>>> other\r\n".to_vec(),
            &format!("{REPORT_PREFIX} landlock abi 3\n"),
        )
        .unwrap(),
        LineMergeOutcome::Conflict
    );

    // Exit 125 with empty stdout MUST fail closed.
    assert!(matches!(
        classify_exit_code(Some(SANDBOX_FAILURE_EXIT), Vec::new(), ""),
        Err(JoinError::MergeFailed { .. })
    ));

    // Exit 125 with sandbox error stderr MUST fail closed even if stdout looks conflicted.
    assert!(matches!(
        classify_exit_code(
            Some(SANDBOX_FAILURE_EXIT),
            b"<<<<<<< current\na\n=======\nb\n>>>>>>> other\n".to_vec(),
            &format!("{REPORT_PREFIX} error: landlock failed\n"),
        ),
        Err(JoinError::MergeFailed { .. })
    ));

    // Exit 125 with non-conflict garbage stdout MUST fail closed.
    assert!(matches!(
        classify_exit_code(
            Some(SANDBOX_FAILURE_EXIT),
            b"not a conflict output\n".to_vec(),
            &format!("{REPORT_PREFIX} landlock abi 3\n"),
        ),
        Err(JoinError::MergeFailed { .. })
    ));
}
