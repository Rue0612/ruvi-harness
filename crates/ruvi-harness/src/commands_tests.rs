//! `:harness` parsing, messages, and one run against a real repository.

use std::process::Command;

use super::*;

#[test]
fn parse_subcommands() {
    assert_eq!(parse(""), Ok(Subcommand::Home), "bare :harness is the home");
    assert_eq!(parse("project"), Ok(Subcommand::Project));
    assert_eq!(parse("code-map"), Ok(Subcommand::CodeMap));
    assert_eq!(parse("teams"), Ok(Subcommand::Teams));
    assert_eq!(parse("sign-in"), Ok(Subcommand::SignIn(None)));
    assert_eq!(
        parse("sign-in claude"),
        Ok(Subcommand::SignIn(Some("claude".into())))
    );
    assert_eq!(parse("notifications"), Ok(Subcommand::Notifications));
    assert_eq!(parse("notes"), Ok(Subcommand::Notes));
    assert_eq!(parse("stats"), Ok(Subcommand::Stats));
    assert_eq!(parse("commands"), Ok(Subcommand::Commands));
    assert_eq!(parse("list"), Ok(Subcommand::List));
    assert_eq!(parse("new claude"), Ok(Subcommand::New("claude".into())));
    assert_eq!(parse("open a-1"), Ok(Subcommand::Open("a-1".into())));
    assert_eq!(parse("remove a-1"), Ok(Subcommand::Remove("a-1".into())));
    assert_eq!(parse("discard a-1"), Ok(Subcommand::Discard("a-1".into())));
    assert_eq!(
        parse("start claude"),
        Ok(Subcommand::Start("claude".into()))
    );
    assert_eq!(
        parse("prompt claude-1  fix the  parser "),
        Ok(Subcommand::Prompt(
            "claude-1".into(),
            "fix the  parser".into()
        )),
        "the rest of the line is the prompt"
    );
    assert_eq!(parse("chat"), Ok(Subcommand::Chat));
    assert_eq!(parse("cancel a-1"), Ok(Subcommand::Cancel("a-1".into())));
    assert_eq!(parse("stop a-1"), Ok(Subcommand::Stop("a-1".into())));
    assert_eq!(parse("running"), Ok(Subcommand::Running));
    assert_eq!(parse("usage"), Ok(Subcommand::Usage));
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
        "start",
        "start a b",
        "prompt",
        "prompt a-1",
        "chat a-1",
        "cancel",
        "stop",
        "running x",
        "usage x",
        "sign-in a b",
        "notifications extra",
        "notes extra",
        "commands extra",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn only_git_commands_take_the_busy_flag() {
    assert!(Subcommand::Start("c".into()).uses_git());
    assert!(Subcommand::New("c".into()).uses_git());
    for sub in [
        Subcommand::Prompt("a".into(), "hi".into()),
        Subcommand::Chat,
        Subcommand::Cancel("a".into()),
        Subcommand::Stop("a".into()),
        Subcommand::Running,
        Subcommand::Usage,
        Subcommand::SignIn(None),
        Subcommand::SignIn(Some("claude".into())),
        Subcommand::Notifications,
        Subcommand::Notes,
        Subcommand::Stats,
        Subcommand::Commands,
    ] {
        assert!(!sub.uses_git(), "{sub:?}");
    }
}

#[cfg(unix)]
#[test]
fn prompt_answers_become_messages() {
    use serde_json::json;
    let reply = prompt_outcome(
        "a-1",
        &json!({ "text": " done \n", "report": { "stop_reason": "end_turn" } }),
    );
    assert_eq!(reply, Outcome::info("a-1: done".into()));
    let empty = prompt_outcome(
        "a-1",
        &json!({ "text": "", "report": { "stop_reason": "cancelled" } }),
    );
    assert_eq!(empty.message, "a-1: turn ended (cancelled)");
    let quota = prompt_outcome(
        "a-1",
        &json!({ "text": "ok", "quotaProblem": "over budget" }),
    );
    assert_eq!(quota, Outcome::warn("a-1: ok; over budget".into()));
    let killed = prompt_outcome("a-1", &json!({ "text": "x", "proxyKilled": true }));
    assert_eq!(killed.level, Level::Warn);
    assert!(
        killed.message.contains("egress proxy"),
        "{}",
        killed.message
    );
    assert_eq!(
        crate::usage::running_text(&json!({ "agents": [] })),
        "no running agents"
    );
    assert_eq!(
        crate::usage::running_text(&json!({ "agents": [{ "id": "c-1", "backend": "claude" }] })),
        "c-1 (claude)"
    );
    let warned = prompt_outcome(
        "a-1",
        &json!({ "text": "ok", "quotaWarnings": ["approaching session cost budget"] }),
    );
    assert_eq!(
        warned,
        Outcome::warn("a-1: ok; approaching session cost budget".into())
    );
}

#[test]
fn agents_need_the_daemon_in_process() {
    let tmp = tempfile::tempdir().unwrap();
    let out = run(
        &Subcommand::Running,
        tmp.path(),
        tmp.path(),
        &HarnessConfig::default(),
    );
    assert_eq!(out.level, Level::Warn);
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

/// Harness ADR `0007`: `:harness start` with no name asks for an agent, the
/// word the config uses.
#[test]
fn start_without_a_name_asks_for_an_agent() {
    let err = parse("start").unwrap_err();
    assert!(err.ends_with("an agent name"), "{err}");
}

#[test]
fn a_subcommand_is_typed_in_any_case_and_keeps_its_argument() {
    assert_eq!(parse("PROJECT"), Ok(Subcommand::Project));
    assert_eq!(
        parse("Open Claude-1"),
        Ok(Subcommand::Open("Claude-1".to_owned()))
    );
    assert_eq!(
        parse("SIGN-IN Claude"),
        Ok(Subcommand::SignIn(Some("Claude".to_owned())))
    );
    assert_eq!(parse("NOTIFICATIONS"), Ok(Subcommand::Notifications));
    assert_eq!(parse("NOTES"), Ok(Subcommand::Notes));
    assert_eq!(parse("Commands"), Ok(Subcommand::Commands));
}

#[test]
fn notes_and_commands_need_ruvi_outside_the_editor() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet"]);
    let config = HarnessConfig::default();
    for sub in [Subcommand::Notes, Subcommand::Stats, Subcommand::Commands] {
        let out = run(&sub, &repo, tmp.path(), &config);
        assert_eq!(out, Outcome::warn(TABS_NEED_RUVI.to_owned()), "{sub:?}");
    }
}
