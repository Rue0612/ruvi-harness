//! `:Agent` parsing, messages, and one run against a real repository.

use std::process::Command;

use super::*;

#[test]
fn parse_subcommands() {
    assert_eq!(parse(""), Ok(Subcommand::List), "bare :Agent lists");
    assert_eq!(parse("list"), Ok(Subcommand::List));
    assert_eq!(parse("new claude"), Ok(Subcommand::New("claude".into())));
    assert_eq!(parse("open a-1"), Ok(Subcommand::Open("a-1".into())));
    assert_eq!(parse("remove a-1"), Ok(Subcommand::Remove("a-1".into())));
    assert_eq!(parse("discard a-1"), Ok(Subcommand::Discard("a-1".into())));
    assert_eq!(
        parse("checkpoint a-1"),
        Ok(Subcommand::Checkpoint("a-1".into(), None))
    );
    assert_eq!(
        parse("checkpoint a-1  fix the parser "),
        Ok(Subcommand::Checkpoint(
            "a-1".into(),
            Some("fix the parser".into())
        )),
        "the rest of the line is the message"
    );
    for bad in [
        "new",
        "remove",
        "open",
        "checkpoint",
        "list x",
        "new a b",
        "start a",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn list_text_marks_missing_worktrees() {
    let w = |id: &str, missing| AgentWorktree {
        id: id.into(),
        path: PathBuf::from(id),
        branch: format!("ruvi/agent/{id}"),
        missing,
        locked_reason: None,
    };
    assert_eq!(list_text(&[]), "no agent worktrees");
    assert_eq!(
        list_text(&[w("a-1", false), w("b-1", true)]),
        "a-1, b-1 (worktree gone, branch kept)"
    );
}

#[test]
fn errors_become_warnings() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(
        &Subcommand::List,
        tmp.path(),
        tmp.path(),
        &HarnessConfig::default(),
    );
    assert_eq!(out.level, Level::Warn);
    assert!(
        out.message.starts_with("not a git repository"),
        "{}",
        out.message
    );
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

#[test]
fn new_open_checkpoint_and_discard_in_a_real_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet"]);
    git(&repo, &["commit", "--quiet", "--allow-empty", "-m", "init"]);
    let config = HarnessConfig::default();
    let run = |sub| run(&sub, &repo, &data, &config);

    let created = run(Subcommand::New("claude".into()));
    assert_eq!(created.level, Level::Info, "{}", created.message);
    assert_eq!(
        created.message,
        "claude-1: new worktree on branch ruvi/agent/claude-1"
    );

    let opened = run(Subcommand::Open("claude-1".into()));
    let (path, title) = opened.open_tab.expect("a tab to open");
    assert_eq!(title, "Agent claude-1");
    std::fs::write(path.join("work.txt"), "x\n").unwrap();

    let committed = run(Subcommand::Checkpoint("claude-1".into(), None));
    assert!(
        committed.message.contains("committed"),
        "{}",
        committed.message
    );
    let again = run(Subcommand::Checkpoint("claude-1".into(), None));
    assert_eq!(again.message, "claude-1: nothing to commit");

    let refused = run(Subcommand::Remove("claude-1".into()));
    assert_eq!(refused.level, Level::Warn, "unmerged work is protected");
    let discarded = run(Subcommand::Discard("claude-1".into()));
    assert_eq!(discarded.message, "claude-1: removed");
    assert_eq!(run(Subcommand::List).message, "no agent worktrees");
}
