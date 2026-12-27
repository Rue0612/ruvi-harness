//! Which values `:harness` completes, and how the daemon's answers become
//! items.

use serde_json::json;

use super::*;

#[test]
fn each_subcommand_completes_the_values_it_takes() {
    let cases = [
        ("open ", Some(Source::Worktrees)),
        ("checkpoint cl", Some(Source::Worktrees)),
        ("remove ", Some(Source::Worktrees)),
        ("discard c", Some(Source::Worktrees)),
        ("prompt ", Some(Source::Running)),
        ("cancel c", Some(Source::Running)),
        ("stop ", Some(Source::Running)),
        ("start ", Some(Source::Backends)),
        ("sign-in ", Some(Source::Backends)),
        ("sign-in cl", Some(Source::Backends)),
        ("  open  cl", Some(Source::Worktrees)),
    ];
    for (args, expected) in cases {
        assert_eq!(source(args), expected, "args {args:?}");
    }
}

#[test]
fn free_text_and_subcommand_names_have_no_daemon_values() {
    // `new` takes a free name; the subcommand names come from the manifest;
    // later words are a prompt or a commit message; `list` takes nothing.
    for args in [
        "",
        "op",
        "new ",
        "new cl",
        "list ",
        "chat ",
        "running ",
        "open claude-1 ",
        "prompt claude-1 fix the",
        "checkpoint claude-1 message",
        "bogus ",
    ] {
        assert_eq!(source(args), None, "args {args:?}");
    }
}

#[test]
fn worktrees_show_their_branch_or_that_the_directory_is_gone() {
    let res = json!({ "worktrees": [
        { "id": "claude-1", "branch": "ruvi/agent/claude-1", "missing": false },
        { "id": "claude-2", "branch": "ruvi/agent/claude-2", "missing": true },
    ] });
    assert_eq!(
        worktree_items(&res),
        [
            Item {
                name: "claude-1".into(),
                desc: "ruvi/agent/claude-1".into()
            },
            Item {
                name: "claude-2".into(),
                desc: "worktree gone, branch kept".into()
            },
        ]
    );
}

#[test]
fn running_agents_of_other_repositories_are_left_out() {
    let res = json!({ "agents": [
        { "id": "claude-1", "backend": "claude", "repoRoot": "/p" },
        { "id": "other-1", "backend": "claude", "repoRoot": "/elsewhere" },
    ] });
    let items = running_items(&res, Path::new("/p"));
    assert_eq!(
        items,
        [Item {
            name: "claude-1".into(),
            desc: "running on claude".into()
        }]
    );
}

#[test]
fn backends_show_their_kind() {
    let res = json!({ "backends": [{ "id": "claude", "kind": "driver" }] });
    assert_eq!(
        backend_items(&res),
        [Item {
            name: "claude".into(),
            desc: "driver agent".into()
        }]
    );
}

#[test]
fn malformed_answers_give_no_items() {
    assert_eq!(worktree_items(&json!({})), []);
    assert_eq!(backend_items(&json!(null)), []);
}
