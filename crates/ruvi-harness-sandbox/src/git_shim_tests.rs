//! Tests for [`classify_git`]: every case guards the Zone A `git` shim against
//! running a program or writing a file chosen by an untrusted agent or
//! repository.

use super::*;

fn args(decision: GitShimDecision) -> Vec<String> {
    match decision {
        GitShimDecision::RunReadOnly { args } => args,
        GitShimDecision::Deny { message } => panic!("expected run, got deny: {message}"),
    }
}

fn denied(argv: &[&str]) -> &'static str {
    match classify_git(argv) {
        GitShimDecision::Deny { message } => message,
        GitShimDecision::RunReadOnly { args } => panic!("expected deny, got run: {args:?}"),
    }
}

fn expected(subcommand: &str, extra: &[&str], rest: &[&str]) -> Vec<String> {
    GIT_SHIM_SAFETY_ARGS
        .iter()
        .copied()
        .chain([subcommand])
        .chain(extra.iter().copied())
        .chain(rest.iter().copied())
        .map(str::to_owned)
        .collect()
}

#[test]
fn allowed_subcommands_get_exactly_the_safety_args() {
    // Verifies: the fsmonitor/hooks/external-diff/pager guards precede the
    // subcommand and diff-like commands also disable ext-diff and textconv.
    // Why: the repository config is untrusted and could name programs.
    for &sub in GIT_SHIM_ALLOWED_SUBCOMMANDS {
        let extra: &[&str] = if GIT_SHIM_DIFF_SUBCOMMANDS.contains(&sub) {
            GIT_SHIM_DIFF_SAFETY_ARGS
        } else {
            &[]
        };
        assert_eq!(
            args(classify_git(&[sub, "--stat", "src/lib.rs"])),
            expected(sub, extra, &["--stat", "src/lib.rs"]),
            "{sub}"
        );
    }
}

#[test]
fn safety_args_are_the_documented_values() {
    // Verifies: the exact guard values, so a change is a deliberate edit.
    assert_eq!(
        args(classify_git(&["status"])),
        [
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "diff.external=",
            "--no-pager",
            "status",
        ]
    );
}

#[test]
fn diff_safety_args_precede_the_pathspec_separator() {
    // Verifies: `--no-ext-diff` is not appended after `--`.
    // Why: after `--` git reads it as a path, silently dropping the guard.
    assert_eq!(
        args(classify_git(&["diff", "--", "a.rs"])),
        expected("diff", GIT_SHIM_DIFF_SAFETY_ARGS, &["--", "a.rs"]),
    );
}

#[test]
fn blame_disables_ext_diff_and_textconv() {
    // Verifies: `blame` gets exactly `--no-ext-diff --no-textconv` right after
    // the subcommand.
    // Why: textconv drivers come from untrusted repository attributes/config.
    assert_eq!(
        args(classify_git(&["blame", "src/lib.rs"])),
        expected(
            "blame",
            &["--no-ext-diff", "--no-textconv"],
            &["src/lib.rs"]
        ),
    );
}

#[test]
fn mutating_subcommands_are_denied() {
    // Verifies: every mutating command gets the mutating message.
    // Why: the harness records changes itself; agents must not move history.
    for &sub in GIT_SHIM_MUTATING_SUBCOMMANDS {
        assert_eq!(denied(&[sub]), DENY_MUTATING, "{sub}");
        assert_eq!(denied(&[sub, "x"]), DENY_MUTATING, "{sub} x");
    }
}

#[test]
fn global_options_before_the_subcommand_are_denied() {
    // Verifies: any option before the subcommand is refused.
    // Why: `-c`, `-C`, `--git-dir`, … redirect git to other config, repository
    // or helper programs and bypass the safety args.
    for argv in [
        &["-c", "core.fsmonitor=evil", "status"][..],
        &["-C", "/etc", "status"],
        &["--git-dir=x", "status"],
        &["--work-tree", "/", "status"],
        &["--exec-path=/x", "status"],
        &["--namespace=x", "status"],
        &["--config-env=a=B", "status"],
        &["--no-pager", "status"],
        &["-p", "log"],
    ] {
        assert_eq!(denied(argv), DENY_GLOBAL_OPTION, "{argv:?}");
    }
}

#[test]
fn dangerous_later_options_are_denied() {
    // Verifies: options that run programs or write files are refused.
    // Why: `--output` writes an agent-chosen path; `--ext-diff`/`--textconv`
    // run configured programs; the pack options and `-c` set programs/config.
    for argv in [
        &["diff", "--ext-diff"][..],
        &["log", "--output=/tmp/x"],
        &["log", "--output", "/tmp/x"],
        &["show", "--textconv"],
        &["show", "HEAD", "--exec=sh"],
        &["log", "-c", "core.pager=sh"],
        &["ls-files", "--upload-pack=sh"],
        &["ls-files", "--receive-pack", "sh"],
        &["log", "--exec-path=/x"],
    ] {
        assert_eq!(denied(argv), DENY_UNSAFE_ARG, "{argv:?}");
    }
}

#[test]
fn abbreviated_dangerous_options_are_denied() {
    // Verifies: unambiguous prefixes of forbidden options are refused.
    // Why: git accepts `--out=x` for `--output=x`.
    for argv in [
        &["log", "--out=/tmp/x"][..],
        &["diff", "--ext"],
        &["show", "--text"],
        &["log", "--upload"],
    ] {
        assert_eq!(denied(argv), DENY_UNSAFE_ARG, "{argv:?}");
    }
}

#[test]
fn harmless_options_and_paths_after_the_separator_are_allowed() {
    // Verifies: no false positives on ordinary options, and nothing after `--`
    // is read as an option.
    // Why: `--oneline`, `--exclude-standard` are common and safe; a file may be
    // named like an option.
    for argv in [
        &["log", "--oneline", "-n", "5"][..],
        &["ls-files", "--exclude-standard"],
        &["log", "--", "--output"],
    ] {
        assert!(
            matches!(classify_git(argv), GitShimDecision::RunReadOnly { .. }),
            "{argv:?}"
        );
    }
}

#[test]
fn nul_bytes_are_denied_anywhere() {
    // Verifies: a NUL in any argument is refused, first.
    // Why: C-string truncation could hide the rest of an argument from the
    // policy while git still sees a shorter, different one.
    assert_eq!(denied(&["status\0", "x"]), DENY_NUL);
    assert_eq!(denied(&["log", "a\0--output=/x"]), DENY_NUL);
    assert_eq!(denied(&["commit", "\0"]), DENY_NUL);
}

#[test]
fn empty_argv_is_denied() {
    // Verifies: bare `git` runs nothing.
    assert_eq!(denied(&[]), DENY_EMPTY);
}

#[test]
fn unknown_subcommands_are_denied() {
    // Verifies: anything off the allow-list (including aliases, `grep`, an
    // empty string and different case) is refused.
    // Why: fail closed; repository aliases are never trusted.
    for sub in ["grep", "frobnicate", "", "STATUS", "status ", "!sh"] {
        assert_eq!(denied(&[sub]), DENY_UNKNOWN, "{sub:?}");
    }
}

#[test]
fn deny_messages_are_fixed_single_lines() {
    // Verifies: messages never echo argv and stay one non-empty line.
    // Why: agent-controlled text must not reach the agent's context via the shim.
    let marker = "zz-unique-marker";
    for argv in [
        &["commit", marker][..],
        &[marker],
        &["-c", marker],
        &["log", "--output", marker],
    ] {
        let message = denied(argv);
        assert!(!message.contains(marker));
        assert!(!message.is_empty() && !message.contains('\n'));
    }
}
