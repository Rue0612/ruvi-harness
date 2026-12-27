//! The harness's own repository, when the project or a stopped git left
//! something in the way.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;

use super::super::accepted::SAVED_MESSAGE;
use super::super::tests::{fixture, run_git};
use super::super::{WorktreeError, WorktreeStore};
use super::tests::{lose_the_project, open, save, start, unused_object};

#[test]
fn a_private_file_with_any_name_is_not_copied() {
    let f = fixture();
    let name = OsStr::from_bytes(b"private-\xfc.txt");
    fs::create_dir_all(f.repo.join(".git/info")).unwrap();
    fs::write(f.repo.join(".git/info/exclude"), b"private-\xfc.txt\n").unwrap();
    fs::write(f.repo.join(name), "secret").unwrap();
    fs::write(f.repo.join("new.txt"), "new").unwrap();
    let agent = start(&f, &open(&f));
    assert!(agent.path.join("new.txt").exists());
    assert!(!agent.path.join(name).exists());
}

/// Git's index names a file that only the project had.
#[test]
fn a_stopped_checkpoint_does_not_stop_the_next_one() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    unused_object(&f, "draft\n");
    let file = agent.path.join("a.txt");
    fs::write(&file, "draft\n").unwrap();
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    let open_file = fs::File::options().append(true).open(&file).unwrap();
    open_file.set_modified(past).unwrap();
    let git = store.worktree_git(&agent).unwrap();
    git.run(&["add", "--all", "--", "."]).unwrap();
    run_git(&f.repo, &["gc", "--quiet", "--prune=now"]);
    let tip = save(&store, &agent);
    lose_the_project(&f);
    let text = run_git(store.common_dir(), &["show", &format!("{tip}:a.txt")]);
    assert_eq!(text, "draft");
}

#[test]
fn a_commit_made_by_hand_is_kept_before_its_files_go() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    unused_object(&f, "by hand\n");
    fs::write(agent.path.join("a.txt"), "by hand\n").unwrap();
    run_git(&agent.path, &["commit", "--quiet", "--all", "-m", "hand"]);
    store.clean(&agent).unwrap();
    run_git(&f.repo, &["gc", "--quiet", "--prune=now"]);
    let (again, made) = store.get_or_remake(&agent.id, || store.head()).unwrap();
    assert!(made);
    let text = fs::read_to_string(again.path.join("a.txt")).unwrap();
    assert_eq!(text, "by hand\n");
}

/// Its chat must not go on without that work, and nobody else gets its name.
#[test]
fn an_agent_from_before_with_only_a_branch_is_told_of() {
    let f = fixture();
    run_git(&f.repo, &["branch", "ruvi/agent/claude-1"]);
    let store = open(&f);
    let err = store
        .get_or_remake("claude-1", || store.head())
        .unwrap_err();
    assert!(matches!(err, WorktreeError::Before(_)), "{err}");
    assert!(store.place_of("claude-1").is_err());
    assert_eq!(start(&f, &store).id, "claude-2");
}

#[test]
fn a_broken_list_of_cut_commits_stays_the_projects_own() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let shallow = f.repo.join(".git/shallow");
    fs::write(&shallow, "junk\n").unwrap();
    let _ = WorktreeStore::open(&f.repo, &f.data);
    fs::remove_file(&shallow).unwrap();
    open(&f).review_range(&agent.id).unwrap();
}

#[test]
fn a_message_names_no_parent() {
    let f = fixture();
    run_git(&f.repo, &["checkout", "--quiet", "--orphan", "other"]);
    let message = format!("parent junk\n\n{SAVED_MESSAGE}");
    run_git(&f.repo, &["commit", "--quiet", "-m", &message]);
    let store = open(&f);
    let agent = store.create("claude").unwrap();
    assert_eq!(store.under_saved(&store.head().unwrap()).unwrap(), None);
    store.review_range(&agent.id).unwrap();
}

#[test]
fn the_configuration_of_the_project_adds_no_setting() {
    let f = fixture();
    run_git(&f.repo, &["config", "extensions.worktreeConfig", "true"]);
    let text = "[extensions]\n\tobjectformat = \"sha1\\n[core]\\n\\tbare = false\"\n";
    fs::write(f.repo.join(".git/config.worktree"), text).unwrap();
    let err = WorktreeStore::open(&f.repo, &f.data).unwrap_err();
    assert!(matches!(err, WorktreeError::Unsupported { .. }), "{err}");
}

#[test]
fn a_partial_clone_is_known_by_a_name_without_a_value() {
    let f = fixture();
    let config = f.repo.join(".git/config");
    let text = fs::read_to_string(&config).unwrap();
    let text = format!("{text}[remote \"o\"]\n\tpromisor\n\turl = /x\n");
    fs::write(&config, text).unwrap();
    let err = WorktreeStore::open(&f.repo, &f.data).unwrap_err();
    assert!(matches!(err, WorktreeError::Unsupported { .. }), "{err}");
}

#[test]
fn a_project_with_the_longest_name_works() {
    let f = fixture();
    let long = f.repo.with_file_name("p".repeat(255));
    fs::rename(&f.repo, &long).unwrap();
    let store = WorktreeStore::open(&long, &f.data).unwrap();
    store.create("claude").unwrap();
}
