//! The harness's own repository: nothing is written in the project, and the
//! agents' work needs nothing of it.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::super::photo::Photo;
use super::super::scratch::scratch_git;
use super::super::tests::{Fixture, fixture, run_git};
use super::super::{AgentGit, AgentWorktree, Identity, WorktreeError, WorktreeStore};
use super::{check_closed, own_dir, project_of};

pub(in crate::worktrees) fn identity() -> Identity {
    Identity {
        name: "t".into(),
        email: "t@example.invalid".into(),
    }
}

pub(in crate::worktrees) fn open(f: &Fixture) -> WorktreeStore {
    WorktreeStore::open(&f.repo, &f.data).unwrap()
}

/// Starts an agent on the user's saved files.
pub(in crate::worktrees) fn start(f: &Fixture, store: &WorktreeStore) -> AgentWorktree {
    let start = store
        .saved_files(&f.data.join("index"), &identity())
        .unwrap();
    store.create_at("claude", &start).unwrap()
}

pub(in crate::worktrees) fn save(store: &WorktreeStore, agent: &AgentWorktree) -> String {
    let saved = store.checkpoint(&agent.id, "m", &identity()).unwrap();
    assert!(saved.is_some());
    store.review_range(&agent.id).unwrap().tip
}

/// A directory with its time, or a file with its text.
type Entry = (PathBuf, Vec<u8>, Option<SystemTime>);

/// Everything under `dir`. Where git may, it renews the time of an object the
/// project has already, so that one doesn't count.
fn everything(dir: &Path) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let changed = fs::metadata(&dir).unwrap().modified().unwrap();
        found.push((dir.clone(), Vec::new(), Some(changed)));
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                found.push((path.clone(), fs::read(&path).unwrap(), None));
            }
        }
    }
    found.sort();
    found
}

/// Fails with the names of what is not as in `before`.
fn assert_untouched(dir: &Path, before: &[Entry]) {
    let now = everything(dir);
    let changed = now.iter().filter(|file| !before.contains(file));
    let gone = before.iter().filter(|file| !now.contains(file));
    let names: Vec<_> = changed.chain(gone).map(|file| &file.0).collect();
    assert!(names.is_empty(), "{names:?}");
}

/// The project deletes all of its Git data.
pub(in crate::worktrees) fn lose_the_project(f: &Fixture) {
    fs::remove_dir_all(f.repo.join(".git/objects")).unwrap();
    fs::create_dir(f.repo.join(".git/objects")).unwrap();
}

/// An object the project has and nothing in it uses.
pub(in crate::worktrees) fn unused_object(f: &Fixture, text: &str) {
    fs::write(f.data.with_file_name("unused"), text).unwrap();
    let file = f.data.with_file_name("unused");
    run_git(
        &f.repo,
        &["hash-object", "-w", "--no-filters", &file.to_string_lossy()],
    );
}

#[test]
fn the_life_of_an_agent_writes_nothing_in_the_project() {
    let f = fixture();
    fs::write(f.repo.join("new.txt"), "not committed\n").unwrap();
    let before = everything(&f.repo.join(".git"));
    let store = open(&f);
    let agent = start(&f, &store);
    let own = AgentGit::new(f.data.join("agent-git"));
    store
        .sync_agent_git(&agent.path, &agent.branch, &own)
        .unwrap();
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    let tip = save(&store, &agent);
    store
        .sync_agent_git(&agent.path, &agent.branch, &own)
        .unwrap();
    let scratch = f.data.join("scratch");
    store.prepare_scratch(&scratch, &tip, None).unwrap();
    assert!(scratch_git(&scratch).zone().dir.exists());
    let photo = Photo::new(&store, &f.data.join("proofs"), &["red"], &tip).unwrap();
    photo.take(&[], b"", &identity()).unwrap();
    photo
        .store()
        .prepare_scratch(&photo.dir().join("red"), &tip, None)
        .unwrap();
    drop(photo);
    store.remove_scratch(&scratch).unwrap();
    let removed = store.remove(&agent.id, true).unwrap();
    assert!(removed.branch_kept.is_none());
    assert_untouched(&f.repo.join(".git"), &before);
    assert_eq!(store.list().unwrap(), Vec::new());
}

#[test]
fn the_work_needs_nothing_of_the_project() {
    let f = fixture();
    fs::write(f.repo.join("a.txt"), "two\n").unwrap();
    run_git(&f.repo, &["commit", "--quiet", "--all", "-m", "second"]);
    unused_object(&f, "not committed\n");
    unused_object(&f, "work\n");
    fs::write(f.repo.join("new.txt"), "not committed\n").unwrap();
    let store = open(&f);
    let agent = start(&f, &store);
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    let tip = save(&store, &agent);
    lose_the_project(&f);

    let own = store.common_dir();
    let show = |file: &str| run_git(own, &["show", &format!("{tip}:{file}")]);
    assert_eq!([show("a.txt"), show("new.txt")], ["work", "not committed"]);
    run_git(own, &["fsck", "--strict"]);
    assert_eq!(run_git(own, &["rev-list", "--count", &tip]), "3");
    let range = store.review_range(&agent.id).unwrap();
    assert!(store.is_in_range(&range.fork, &range));
    assert!(!store.is_merged(&agent));
    fs::write(agent.path.join("a.txt"), "more\n").unwrap();
    save(&store, &agent);
    let agent_git = AgentGit::new(f.data.join("agent-git"));
    store
        .sync_agent_git(&agent.path, &agent.branch, &agent_git)
        .unwrap();
}

#[test]
fn a_second_start_needs_nothing_of_the_project() {
    let f = fixture();
    let store = open(&f);
    let first = start(&f, &store);
    fs::write(f.repo.join("a.txt"), "two\n").unwrap();
    fs::write(f.repo.join("b.txt"), "b\n").unwrap();
    run_git(&f.repo, &["add", "--all"]);
    run_git(&f.repo, &["commit", "--quiet", "-m", "second"]);
    // Back at what the first commit had.
    fs::write(f.repo.join("a.txt"), "one\n").unwrap();
    run_git(&f.repo, &["commit", "--quiet", "--all", "-m", "third"]);
    let second = start(&f, &store);
    lose_the_project(&f);
    for agent in [first, second] {
        let tip = store.review_range(&agent.id).unwrap().tip;
        run_git(store.common_dir(), &["archive", "--output=/dev/null", &tip]);
    }
    run_git(store.common_dir(), &["fsck", "--strict"]);
}

#[test]
fn a_commit_made_by_hand_is_kept_too() {
    let f = fixture();
    unused_object(&f, "by hand\n");
    let store = open(&f);
    let agent = start(&f, &store);
    fs::write(agent.path.join("a.txt"), "by hand\n").unwrap();
    run_git(
        &agent.path,
        &["commit", "--quiet", "--all", "-m", "by hand"],
    );
    fs::write(agent.path.join("b.txt"), "b\n").unwrap();
    let tip = save(&store, &agent);
    lose_the_project(&f);
    let text = run_git(store.common_dir(), &["show", &format!("{tip}:a.txt")]);
    assert_eq!(text, "by hand");
    run_git(store.common_dir(), &["fsck", "--strict"]);
}

#[test]
fn accepted_code_is_kept_too() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let old = store.tip(&agent.path).unwrap();
    unused_object(&f, "accepted\n");
    let draft =
        super::super::tree_draft::TreeDraft::new(&store, f.data.join("draft-index")).unwrap();
    draft.read(&old).unwrap();
    draft.put("a.txt", None, "accepted\n").unwrap();
    let new = WorktreeStore::commit_accepted(&draft, &old, &identity()).unwrap();
    store
        .advance(&agent.path, &agent.branch, (&old, &new))
        .unwrap();
    lose_the_project(&f);
    let text = run_git(store.common_dir(), &["show", &format!("{new}:a.txt")]);
    assert_eq!(text, "accepted");
    // It is the user's already.
    assert!(store.is_merged(&agent));
}

#[test]
fn a_review_starts_where_the_agent_did() {
    let f = fixture();
    fs::write(f.repo.join("new.txt"), "not committed\n").unwrap();
    let store = open(&f);
    let agent = start(&f, &store);
    let at = store.tip(&agent.path).unwrap();
    // The user goes on, and even starts the history again.
    run_git(&f.repo, &["checkout", "--quiet", "--orphan", "other"]);
    run_git(
        &f.repo,
        &["commit", "--quiet", "--all", "-m", "new history"],
    );
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    let tip = save(&store, &agent);
    let range = store.review_range(&agent.id).unwrap();
    assert_eq!((range.fork, range.tip), (at, tip));
}

/// Git's cleaning would drop what the project has too.
#[test]
fn the_user_can_clean_the_repository() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    let tip = save(&store, &agent);
    let gc = ["gc", "--quiet", "--prune=now"];
    run_git(&agent.path, &gc);
    lose_the_project(&f);
    run_git(store.common_dir(), &["fsck", "--strict"]);
    run_git(store.common_dir(), &["archive", "--output=/dev/null", &tip]);
    fs::write(agent.path.join("a.txt"), "more\n").unwrap();
    save(&store, &agent);
}

/// A kill leaves git's locks and half a pack.
#[test]
fn what_a_stopped_git_left_goes() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    let own = store.common_dir();
    let left = [
        "refs/ruvi/latest.lock",
        "refs/ruvi/start/claude-2.lock",
        "refs/ruvi/kept/claude-1.lock",
        "packed-refs.lock",
        "objects/pack/tmp_pack_abc123",
    ]
    .map(|name| own.join(name));
    for file in &left {
        fs::write(file, "").unwrap();
    }
    super::leftovers::start_again(&f.data);
    let store = open(&f);
    assert!(!left.iter().any(|file| file.exists()));
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    save(&store, &agent);
    assert_eq!(start(&f, &store).id, "claude-2");
}

#[test]
fn a_repository_that_was_half_made_is_made_again() {
    let f = fixture();
    let own = own_dir(&f.data, &f.repo);
    let half = own.with_file_name(".making").join(own.file_name().unwrap());
    fs::create_dir_all(half.join("objects")).unwrap();
    fs::write(half.join("config"), "[core").unwrap();
    let store = open(&f);
    start(&f, &store);
    assert_eq!(store.common_dir(), own);
    assert!(!half.exists());
}

#[test]
fn the_rules_of_the_project_about_files_hold() {
    let f = fixture();
    let rules = f.data.with_file_name("rules \"1\"");
    fs::write(&rules, "by-config\n").unwrap();
    let info = f.repo.join(".git/info");
    fs::create_dir_all(&info).unwrap();
    fs::write(info.join("exclude"), "by-exclude\n").unwrap();
    fs::write(info.join("attributes"), "*.crlf text eol=crlf\n").unwrap();
    let path = rules.to_string_lossy();
    run_git(&f.repo, &["config", "core.excludesFile", &path]);
    let store = open(&f);
    let agent = start(&f, &store);
    for name in ["by-config", "by-exclude", "later", "kept"] {
        fs::write(agent.path.join(name), "x\n").unwrap();
    }
    fs::write(agent.path.join("x.crlf"), "x\r\n").unwrap();
    // The user changes them while the agent works.
    fs::write(info.join("exclude"), "by-exclude\nlater\n").unwrap();
    let store = open(&f);
    let tip = save(&store, &agent);
    let files = run_git(store.common_dir(), &["ls-tree", "--name-only", "-r", &tip]);
    assert_eq!(files, "a.txt\nkept\nx.crlf");
    let text = run_git(
        store.common_dir(),
        &["cat-file", "-s", &format!("{tip}:x.crlf")],
    );
    assert_eq!(text, "2");
}

#[test]
fn a_project_is_found_from_its_agents_worktree() {
    let f = fixture();
    let store = open(&f);
    let agent = start(&f, &store);
    // The agent may have written this one.
    fs::write(agent.path.join(".git"), "gitdir: /elsewhere\n").unwrap();
    fs::create_dir(agent.path.join("src")).unwrap();
    for inside in [agent.path.clone(), agent.path.join("src")] {
        assert_eq!(project_of(&inside, &f.data).unwrap().unwrap(), f.repo);
        let found = WorktreeStore::open(&inside, &f.data).unwrap();
        assert_eq!(found.repo_root(), store.repo_root());
        assert_eq!(found.common_dir(), store.common_dir());
    }
    assert!(project_of(&f.repo, &f.data).unwrap().is_none());
}

#[test]
fn an_agent_from_before_stays_in_the_project_untouched() {
    let f = fixture();
    let old = open(&f).base().join("claude-1");
    let path = old.to_string_lossy();
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    run_git(
        &f.repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "ruvi/agent/claude-1",
            &path,
        ],
    );
    fs::write(old.join("a.txt"), "old work\n").unwrap();
    let before = everything(&f.repo.join(".git"));
    let store = open(&f);
    assert_eq!(store.list().unwrap(), Vec::new());
    let err = store.get("claude-1").unwrap_err();
    assert!(matches!(err, WorktreeError::Elsewhere { .. }), "{err}");
    let again = store.get_or_remake("claude-1", || store.head());
    assert!(matches!(again, Err(WorktreeError::Elsewhere { .. })));
    assert!(store.remove("claude-1", true).is_err());
    assert_eq!(start(&f, &store).id, "claude-2");
    assert_untouched(&f.repo.join(".git"), &before);
    assert_eq!(fs::read_to_string(old.join("a.txt")).unwrap(), "old work\n");
}

#[test]
fn projects_that_agents_cannot_work_in_say_why() {
    let refused = |f: &Fixture, why: &str| {
        let err = WorktreeStore::open(&f.repo, &f.data)
            .unwrap_err()
            .to_string();
        assert!(err.contains(why), "{err}");
        assert!(!f.data.join("git").exists());
    };
    let f = fixture();
    run_git(&f.repo, &["config", "remote.origin.promisor", "true"]);
    refused(&f, "partial clone");
    let f = fixture();
    run_git(&f.repo, &["config", "extensions.partialClone", "origin"]);
    refused(&f, "partial clone");
    let f = fixture();
    fs::write(f.repo.join(".git/objects/info/alternates"), "/elsewhere\n").unwrap();
    refused(&f, "another repository");
}

#[test]
fn a_shallow_clone_works() {
    let f = fixture();
    fs::write(f.repo.join("a.txt"), "two\n").unwrap();
    run_git(&f.repo, &["commit", "--quiet", "--all", "-m", "second"]);
    let shallow = f.data.with_file_name("shallow");
    let (from, to) = (
        format!("file://{}", f.repo.display()),
        shallow.to_string_lossy(),
    );
    run_git(&f.repo, &["clone", "--quiet", "--depth=1", &from, &to]);
    let store = WorktreeStore::open(&shallow, &f.data).unwrap();
    let agent = store.create("claude").unwrap();
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    // On top of the clone's own history.
    let tip = save(&store, &agent);
    assert_eq!(
        run_git(store.common_dir(), &["rev-list", "--count", &tip]),
        "2"
    );
    fs::remove_dir_all(shallow.join(".git/objects/pack")).unwrap();
    run_git(store.common_dir(), &["fsck", "--strict"]);
}

#[test]
fn a_repository_with_longer_ids_works() {
    let f = fixture();
    let repo = f.data.with_file_name("sha256");
    fs::create_dir(&repo).unwrap();
    run_git(&repo, &["init", "--quiet", "--object-format=sha256"]);
    fs::write(repo.join("a.txt"), "one\n").unwrap();
    run_git(&repo, &["add", "--all"]);
    run_git(&repo, &["commit", "--quiet", "-m", "first"]);
    let store = WorktreeStore::open(&repo, &f.data).unwrap();
    let agent = store.create("claude").unwrap();
    fs::write(agent.path.join("a.txt"), "work\n").unwrap();
    assert_eq!(save(&store, &agent).len(), 64);
}

#[test]
fn a_worktree_of_the_user_is_the_same_project() {
    let f = fixture();
    let theirs = f.data.with_file_name("theirs");
    let path = theirs.to_string_lossy();
    run_git(&f.repo, &["worktree", "add", "--quiet", "--detach", &path]);
    let store = WorktreeStore::open(&theirs, &f.data).unwrap();
    assert_eq!(store.repo_root(), f.repo);
    assert_eq!(store.common_dir(), open(&f).common_dir());
}

#[test]
fn in_a_sandbox_the_project_must_be_closed() {
    let f = fixture();
    let dot_git = f.repo.join(".git");
    assert!(check_closed(&dot_git, false).is_ok());
    // Root writes also where nobody may.
    if !rustix::process::geteuid().is_root() {
        let rights = |dirs: &[PathBuf], mode| {
            for dir in dirs {
                fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
            }
        };
        let all: Vec<_> = everything(&dot_git).into_iter().map(|e| e.0).collect();
        rights(&all, 0o500);
        assert!(check_closed(&dot_git, true).is_ok());
        let hooks = dot_git.join("info");
        rights(std::slice::from_ref(&hooks), 0o700);
        assert!(check_closed(&dot_git, true).is_err(), "one is open");
        rights(&all, 0o700);
    }
    let err = check_closed(&dot_git, true).unwrap_err().to_string();
    assert!(err.contains("can be written"), "{err}");
}
