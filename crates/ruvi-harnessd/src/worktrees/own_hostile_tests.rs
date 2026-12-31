//! The harness's own repository, when the project or a stopped git left
//! something in the way.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

use super::super::accepted::SAVED_MESSAGE;
use super::super::photo::Photo;
use super::super::tests::{fixture, run_git};
use super::super::{WorktreeError, WorktreeStore};
use super::check_closed;
use super::tests::{identity, open, start, unused_object};
use crate::git::tests::{pipe, soon};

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

/// Editors put a mark at the start of a file, which git passes over.
#[test]
fn a_mark_at_the_start_of_the_rules_hides_none() {
    let f = fixture();
    fs::create_dir_all(f.repo.join(".git/info")).unwrap();
    fs::write(f.repo.join(".git/info/exclude"), "\u{feff}secret.txt\n").unwrap();
    fs::write(f.repo.join("secret.txt"), "secret").unwrap();
    let store = open(&f);
    assert!(!start(&f, &store).path.join("secret.txt").exists());
    let head = store.head().unwrap();
    let photo = Photo::new(&store, &f.data.join("photo"), &[], &head).unwrap();
    let taken = photo
        .take(&[], b"\xef\xbb\xbfother\n", &identity())
        .unwrap();
    let files = run_git(
        photo.store().common_dir(),
        &["ls-tree", "--name-only", &taken],
    );
    assert!(!files.contains("secret.txt"), "{files}");
}

#[test]
fn a_socket_does_not_open_the_project() {
    let f = fixture();
    let _socket = UnixListener::bind(f.repo.join(".git/daemon.ipc")).unwrap();
    std::os::unix::fs::symlink("/dev/null", f.repo.join(".git/info/exclude.new")).unwrap();
    fs::rename(
        f.repo.join(".git/info/exclude.new"),
        f.repo.join(".git/info/exclude"),
    )
    .unwrap();
    open(&f);
    if rustix::process::geteuid().is_root() {
        return; // Root writes also where nobody may.
    }
    let dot_git = f.repo.join(".git");
    let dirs = || fs::read_dir(&dot_git).unwrap().map(|e| e.unwrap().path());
    let own = |path: &std::path::Path| path.is_dir() || path.is_file();
    let rights = |mode| {
        for path in dirs()
            .filter(|path| own(path))
            .chain([dot_git.join("objects/pack")])
        {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    rights(0o500);
    fs::set_permissions(&dot_git, fs::Permissions::from_mode(0o500)).unwrap();
    let closed = check_closed(&dot_git, true);
    fs::set_permissions(&dot_git, fs::Permissions::from_mode(0o700)).unwrap();
    rights(0o700);
    closed.unwrap();
}

/// Why: a new agent would take the branch for its own, and delete it when it
/// can't start.
#[test]
fn a_git_that_was_stopped_does_not_say_that_there_is_no_branch() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    assert!(store.has_branch(&agent.branch).unwrap());
    assert!(!store.has_branch("ruvi/agent/other").unwrap());
    pipe(&f.own().join("config"));
    assert!(soon(|| store.has_branch(&agent.branch)).is_err());
}

/// Why: the work is still in the files, and the next checkpoint has to take it.
#[test]
fn a_checkpoint_that_was_stopped_loses_no_work() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    fs::write(agent.path.join("work.txt"), "work\n").unwrap();
    pipe(&agent.path.join(".gitignore"));
    let save = || store.checkpoint(&agent.id, "work", &identity());
    let began = Instant::now();
    assert!(soon(save).is_err());
    assert!(began.elapsed() < Duration::from_secs(30));
    fs::remove_file(agent.path.join(".gitignore")).unwrap();
    assert!(save().unwrap().is_some());
    let kept = run_git(&agent.path, &["show", "HEAD:work.txt"]);
    assert_eq!(kept, "work");
}
