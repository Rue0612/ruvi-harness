//! The commit a new agent starts from, on real git repositories.

use std::fs;
use std::time::{Duration, SystemTime};

use super::super::tests::{Fixture, fixture, run_git};
use super::*;

fn identity() -> Identity {
    Identity {
        name: "h".to_owned(),
        email: "h@example.invalid".to_owned(),
    }
}

fn store(fx: &Fixture) -> WorktreeStore {
    WorktreeStore::open(&fx.repo, &fx.data).unwrap()
}

fn saved(fx: &Fixture) -> String {
    let index = fx.data.join("start-index");
    let commit = store(fx).saved_files(&index, &identity()).unwrap();
    assert!(!index.exists(), "nothing is left behind");
    commit
}

#[test]
fn committed_files_need_no_commit() {
    let fx = fixture();
    assert_eq!(saved(&fx), store(&fx).head().unwrap());
}

#[test]
fn a_new_agent_has_the_saved_files() {
    let fx = fixture();
    fs::write(fx.repo.join(".gitignore"), ".env\n").unwrap();
    fs::write(fx.repo.join(".env"), "secret\n").unwrap();
    fs::write(fx.repo.join("a.txt"), "saved\n").unwrap();
    fs::create_dir(fx.repo.join("dir")).unwrap();
    fs::write(fx.repo.join("dir/new.txt"), "new\n").unwrap();
    let git = store(&fx).project();
    let status = || git.run(&["status", "--porcelain", "-uall"]).unwrap();
    let before = status();

    let start = saved(&fx);
    let agent = store(&fx).create_at("claude", &start).unwrap();
    let read = |path: &str| fs::read_to_string(agent.path.join(path)).unwrap();
    assert_eq!(read("a.txt"), "saved\n");
    assert_eq!(read("dir/new.txt"), "new\n");
    assert!(!agent.path.join(".env").exists(), "git ignores it");
    assert_eq!(status(), before, "the user's index is not touched");

    // None of it is the agent's work.
    let store = store(&fx);
    assert!(!store.has_work_after(&start, &agent.branch).unwrap());
    let head = store.head().unwrap();
    let marked = store.accepted_between(&head, &start).unwrap();
    assert_eq!(marked.len(), 1);
    assert_eq!((&marked[0].id, &marked[0].parent), (&start, &head));
    store.remove(&agent.id, false).unwrap();
}

#[test]
fn a_deleted_file_is_not_there() {
    let fx = fixture();
    fs::remove_file(fx.repo.join("a.txt")).unwrap();
    let agent = store(&fx).create_at("claude", &saved(&fx)).unwrap();
    assert!(!agent.path.join("a.txt").exists());
}

/// What the user staged and then changed again counts as it is on disk.
#[test]
fn the_disk_wins_over_the_index() {
    let fx = fixture();
    fs::write(fx.repo.join("a.txt"), "staged\n").unwrap();
    run_git(&fx.repo, &["add", "a.txt"]);
    fs::write(fx.repo.join("a.txt"), "on disk\n").unwrap();
    let agent = store(&fx).create_at("claude", &saved(&fx)).unwrap();
    let text = fs::read_to_string(agent.path.join("a.txt")).unwrap();
    assert_eq!(text, "on disk\n");
    let staged = store(&fx).project().run(&["show", ":a.txt"]).unwrap();
    assert_eq!(staged, "staged");
}

/// The project's own file with ignore rules counts, as it does for the user.
#[test]
fn the_projects_own_excludes_file_counts() {
    let fx = fixture();
    let rules = fx.data.join("rules");
    fs::create_dir_all(&fx.data).unwrap();
    fs::write(&rules, "private.txt\n").unwrap();
    run_git(
        &fx.repo,
        &["config", EXCLUDES_FILE, &rules.to_string_lossy()],
    );
    fs::write(fx.repo.join("private.txt"), "mine\n").unwrap();
    assert_eq!(saved(&fx), store(&fx).head().unwrap());
}

/// A file saved in the same instant as the index, with the same size, looks
/// unchanged. Git reads it again only while the index is no newer.
#[test]
fn a_file_saved_with_the_index_counts() {
    let fx = fixture();
    let file = fx.repo.join("a.txt");
    let then = SystemTime::now() - Duration::from_secs(60);
    let set_time = |path: &Path| {
        let open = fs::File::options().append(true).open(path).unwrap();
        open.set_modified(then).unwrap();
    };
    set_time(&file);
    // Leaves only the size and the time to tell the two texts apart.
    run_git(&fx.repo, &["config", "core.trustctime", "false"]);
    run_git(&fx.repo, &["update-index", "--refresh"]);
    let old = fs::read_to_string(&file).unwrap();
    let new = old.to_uppercase();
    assert_ne!(old, new);
    fs::write(&file, &new).unwrap();
    set_time(&file);
    set_time(&fx.repo.join(".git/index"));
    let agent = store(&fx).create_at("claude", &saved(&fx)).unwrap();
    assert_eq!(fs::read_to_string(agent.path.join("a.txt")).unwrap(), new);
}

#[test]
fn a_chat_still_being_deleted_keeps_its_id() {
    let fx = fixture();
    let store = store(&fx);
    fs::create_dir_all(store.chats.join(".deleting-claude-1-4242-0")).unwrap();
    assert_eq!(store.create("claude").unwrap().id, "claude-2");
}

#[test]
fn a_file_is_read_from_the_version_alone() {
    const NAME: &str = "RULES.md";
    let fx = fixture();
    let read = |commit: &str, most| store(&fx).text_at(commit, NAME, most).unwrap();
    assert_eq!(read(&saved(&fx), 9), SavedText::None);

    let path = fx.repo.join(NAME);
    fs::write(&path, " one\n").unwrap();
    let first = saved(&fx);
    fs::write(&path, "another\n").unwrap();
    assert_eq!(read(&first, 5), SavedText::Text(" one\n".to_owned()));
    assert_eq!(
        read(&first, 4),
        SavedText::NotShown,
        "longer than asked for"
    );

    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", &path).unwrap();
    assert_eq!(read(&saved(&fx), 99), SavedText::NotShown);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("inside"), "x").unwrap();
    assert_eq!(read(&saved(&fx), 99), SavedText::None);
}

#[test]
fn only_what_a_commit_has_is_found() {
    let fx = fixture();
    fs::create_dir(fx.repo.join("dir")).unwrap();
    fs::write(fx.repo.join("dir/a b.txt"), "x\n").unwrap();
    let start = saved(&fx);
    let has = |path: &str| store(&fx).has_at(&start, path).unwrap_or(false);
    for path in ["dir", "dir/", "dir/a b.txt"] {
        assert!(has(path), "{path}");
    }
    for path in [
        "",
        "di",
        "dir/*",
        "dir/a b.txt/",
        "dir/a",
        ":(top)dir",
        ":/dir",
    ] {
        assert!(!has(path), "{path}");
    }
}
