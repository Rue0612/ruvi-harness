//! The copy of the user's files, on real git repositories.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::super::tests::fixture;
use super::super::{Identity, WorktreeStore};
use super::{OpenText, Photo};
use crate::git::{GitError, Late};

const WORKTREES: &[&str] = &["red", "head"];

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn identity() -> Identity {
    Identity {
        name: "Harness".into(),
        email: "harness@example.invalid".into(),
    }
}

struct Fixture {
    tmp: tempfile::TempDir,
    store: WorktreeStore,
    base: String,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        fs::write(repo.join("a.rs"), "old").unwrap();
        fs::write(repo.join(".gitignore"), ".env\n").unwrap();
        git(&repo, &["add", "--all"]);
        git(&repo, &["commit", "--quiet", "-m", "base"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
        Self { tmp, store, base }
    }

    fn repo(&self) -> PathBuf {
        self.tmp.path().join("repo")
    }

    fn dir(&self) -> PathBuf {
        self.tmp.path().join("proofs")
    }

    fn photo(&self) -> Photo<'_> {
        Photo::new(&self.store, &self.dir(), WORKTREES, &self.base).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.repo().join(path), text).unwrap();
    }
}

fn take(photo: &Photo<'_>, open: &[OpenText]) -> String {
    photo.take(open, b"*.key\n", &identity()).unwrap()
}

fn show(photo: &Photo<'_>, commit: &str, path: &str) -> String {
    git(
        photo.store().repo_root(),
        &["show", &format!("{commit}:{path}")],
    )
}

fn files(photo: &Photo<'_>, commit: &str) -> String {
    git(
        photo.store().repo_root(),
        &["ls-tree", "-r", "--name-only", commit],
    )
}

/// Every file under `dir` and its bytes.
fn contents(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(contents(&path));
        } else {
            all.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    all.sort();
    all
}

/// The copy has what is on disk, committed or not, and the open text of the
/// files named. The project's Git doesn't change by a byte.
#[test]
fn it_holds_the_files_as_they_are() {
    let fx = Fixture::new();
    fx.write("a.rs", "accepted");
    fx.write("new.rs", "accepted, new");
    fx.write("open.rs", "on disk");
    let before = contents(&fx.repo());
    let photo = fx.photo();
    let open = OpenText {
        path: "open.rs".into(),
        text: "not saved".into(),
    };
    let taken = take(&photo, &[open]);
    assert_eq!(files(&photo, &taken), ".gitignore\na.rs\nnew.rs\nopen.rs");
    assert_eq!(show(&photo, &taken, "a.rs"), "accepted");
    assert_eq!(show(&photo, &taken, "open.rs"), "not saved");
    drop(photo);
    assert_eq!(contents(&fx.repo()), before);
}

/// Undone, committed by hand, on another branch: the copy is always what
/// the files are now.
#[test]
fn it_follows_what_the_user_does_by_hand() {
    let fx = Fixture::new();
    let tree = |rev: &str| git(&fx.repo(), &["rev-parse", &format!("{rev}^{{tree}}")]);
    let taken = || {
        let photo = fx.photo();
        let commit = take(&photo, &[]);
        let tree = format!("{commit}^{{tree}}");
        git(photo.store().repo_root(), &["rev-parse", &tree])
    };
    fx.write("a.rs", "accepted");
    assert_ne!(taken(), tree("HEAD"));
    fx.write("a.rs", "old");
    assert_eq!(taken(), tree("HEAD"));
    fx.write("a.rs", "accepted");
    git(&fx.repo(), &["commit", "--quiet", "-am", "by hand"]);
    assert_eq!(taken(), tree("HEAD"));
    git(&fx.repo(), &["checkout", "--quiet", "--detach", &fx.base]);
    assert_eq!(taken(), tree(&fx.base));
}

/// A file git ignores stays out, whichever of the three places says so.
#[test]
fn ignored_files_stay_out() {
    let fx = Fixture::new();
    let info = fx.repo().join(".git/info");
    fs::create_dir_all(&info).unwrap();
    fs::write(info.join("exclude"), "private.txt\n").unwrap();
    for path in [".env", "private.txt", "my.key"] {
        fx.write(path, "secret");
    }
    let photo = fx.photo();
    let taken = take(&photo, &[]);
    assert_eq!(files(&photo, &taken), ".gitignore\na.rs");
}

/// Once dropped, nothing on disk has the user's text, and its worktrees are
/// ready for the next one.
#[test]
fn dropping_it_erases_it() {
    const SECRET: &str = "only in the user's files";
    let fx = Fixture::new();
    fx.write("a.rs", SECRET);
    for _ in 0..2 {
        let photo = fx.photo();
        let taken = take(&photo, &[]);
        for name in WORKTREES {
            let worktree = fx.dir().join(name);
            photo
                .store()
                .prepare_scratch(&worktree, &taken, None)
                .unwrap();
            assert_eq!(fs::read_to_string(worktree.join("a.rs")).unwrap(), SECRET);
        }
        let blob = git(
            photo.store().repo_root(),
            &["rev-parse", &format!("{taken}:a.rs")],
        );
        drop(photo);
        for (path, bytes) in contents(&fx.dir()) {
            assert!(
                !bytes
                    .windows(SECRET.len())
                    .any(|part| part == SECRET.as_bytes()),
                "{path:?}"
            );
        }
        for name in WORKTREES.iter().map(|name| format!("{name}-git/.git")) {
            let kept = Command::new("git")
                .arg(format!("--git-dir={}", fx.dir().join(name).display()))
                .args(["cat-file", "-e", &blob])
                .output()
                .unwrap();
            assert!(!kept.status.success());
        }
        let text = fs::read_to_string(fx.dir().join("red/a.rs")).unwrap();
        assert_eq!(text, "old");
        assert!(super::is_clean(
            &fx.dir().join(super::REPO_DIR),
            &super::lender_line(&fx.store).unwrap()
        ));
    }
}

/// A daemon that died in the middle leaves the copy. The next one erases it
/// and works.
#[test]
fn a_copy_left_by_a_crash_is_erased() {
    let fx = Fixture::new();
    fx.write("a.rs", "left behind");
    let photo = fx.photo();
    let left = take(&photo, &[]);
    let red = fx.dir().join("red");
    photo.store().prepare_scratch(&red, &left, None).unwrap();
    std::mem::forget(photo);
    fx.write("a.rs", "now");
    let photo = fx.photo();
    assert!(!red.exists());
    let taken = take(&photo, &[]);
    photo.store().prepare_scratch(&red, &taken, None).unwrap();
    assert_eq!(fs::read_to_string(red.join("a.rs")).unwrap(), "now");
}

/// Worktrees that an older version made in the project itself are taken out
/// of it.
#[test]
fn worktrees_of_the_project_move_to_the_copy() {
    let fx = Fixture::new();
    let red = fx.dir().join("red");
    fx.store.prepare_scratch(&red, &fx.base, None).unwrap();
    let photo = fx.photo();
    photo.store().prepare_scratch(&red, &fx.base, None).unwrap();
    let listed = git(&fx.repo(), &["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 1, "{listed}");
}

/// The open text can't be put outside the project or in Git's own files.
#[test]
fn open_text_stays_in_the_project() {
    let fx = Fixture::new();
    let photo = fx.photo();
    for path in ["../a", "/a", ".git/config", ""] {
        let open = OpenText {
            path: path.into(),
            text: "x".into(),
        };
        assert!(photo.take(&[open], b"", &identity()).is_err(), "{path}");
    }
}

/// Why: an index made again leaves out new files that are ignored too.
#[test]
fn a_git_that_was_stopped_does_not_say_that_the_index_is_no_use() {
    let f = fixture();
    let store = WorktreeStore::open(&f.repo, &f.data).unwrap();
    let copied = store.copy_index_to(&f.repo.join("copy"), "HEAD", |args| {
        assert_eq!(args[0], "ls-files");
        let (command, why) = ("ls-files".to_owned(), Late::Still);
        Err(GitError::Late { command, why })
    });
    assert!(copied.is_err());
}
