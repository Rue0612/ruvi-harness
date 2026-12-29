//! Trees put together away from any checkout, on real git repositories.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::super::{Identity, WorktreeStore};
use super::TreeDraft;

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
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

struct Fixture {
    tmp: tempfile::TempDir,
    store: WorktreeStore,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
        Self { tmp, store }
    }

    fn repo(&self) -> PathBuf {
        self.tmp.path().join("repo")
    }

    /// A commit that holds exactly `files`, on top of `parent`.
    fn commit(&self, files: &[(&str, &str)], parent: Option<&str>) -> String {
        let repo = self.repo();
        if let Some(parent) = parent {
            git(&repo, &["checkout", "--quiet", "--detach", parent]);
            git(&repo, &["rm", "-rfq", "--ignore-unmatch", "."]);
        }
        for (path, text) in files {
            let file = repo.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        git(&repo, &["add", "--all"]);
        git(&repo, &["commit", "--quiet", "--allow-empty", "-m", "c"]);
        git(&repo, &["rev-parse", "HEAD"])
    }

    fn draft(&self) -> TreeDraft<'_> {
        TreeDraft::new(&self.store, self.tmp.path().join("drafts/index")).unwrap()
    }

    fn text(&self, commit: &str, path: &str) -> String {
        git(
            self.store.common_dir(),
            &["show", &format!("{commit}:{path}")],
        )
    }

    fn files(&self, commit: &str) -> String {
        git(
            self.store.common_dir(),
            &["ls-tree", "-r", "--name-only", commit],
        )
    }
}

fn identity() -> Identity {
    Identity {
        name: "Harness".into(),
        email: "harness@example.invalid".into(),
    }
}

/// What only one side changed is taken without anyone being asked, also when
/// it isn't text; only the file both sides changed is contested. The
/// checkout, its index and its branch stay as they were.
#[test]
fn only_what_both_sides_changed_is_contested() {
    let fx = Fixture::new();
    let old = [("a", "a"), ("b", "b"), ("both", "0"), ("gone", "g")];
    let base = fx.commit(&old, None);
    let ours = [("a", "a1"), ("b", "b"), ("both", "1"), ("gone", "g")];
    let ours = fx.commit(&ours, Some(&base));
    let theirs = [("a", "a"), ("b", "b\0"), ("both", "2"), ("new", "n")];
    let theirs = fx.commit(&theirs, Some(&base));
    let before = git(&fx.repo(), &["status", "--porcelain=v2", "--branch"]);

    let draft = fx.draft();
    let contested = draft.join(&base, &ours, &theirs).unwrap();
    assert_eq!(contested.len(), 1, "{contested:?}");
    let file = &contested[0];
    assert_eq!(file.path, "both");
    assert!(file.sides().into_iter().all(Option::is_some));
    draft.put(&file.path, file.mode(), "12").unwrap();
    let joined = draft.commit(&ours, "joined", &identity()).unwrap();

    assert_eq!(fx.files(&joined), "a\nb\nboth\nnew");
    assert_eq!(fx.text(&joined, "a"), "a1");
    assert_eq!(fx.text(&joined, "b"), "b\0");
    assert_eq!(fx.text(&joined, "both"), "12");
    let parent = git(fx.store.common_dir(), &["rev-parse", &format!("{joined}^")]);
    assert_eq!(parent, ours);
    let after = git(&fx.repo(), &["status", "--porcelain=v2", "--branch"]);
    assert_eq!(after, before);
}

/// A file deleted on one side and changed on the other is contested, and
/// can be kept or removed.
#[test]
fn a_deleted_file_that_changed_is_contested() {
    let fx = Fixture::new();
    let base = fx.commit(&[("a", "0"), ("b", "0")], None);
    let ours = fx.commit(&[("a", "1"), ("b", "1")], Some(&base));
    let theirs = fx.commit(&[], Some(&base));
    let draft = fx.draft();
    let contested = draft.join(&base, &ours, &theirs).unwrap();
    assert_eq!(contested.len(), 2);
    assert!(contested.iter().all(|file| file.other.is_none()));
    draft.remove("a").unwrap();
    draft.put("b", contested[1].mode(), "1").unwrap();
    let joined = draft.commit(&ours, "joined", &identity()).unwrap();
    assert_eq!(fx.files(&joined), "b");
    assert_eq!(fx.text(&joined, "b"), "1");
}

/// An executable file stays one, whichever side made it so.
#[cfg(unix)]
#[test]
fn a_joined_file_stays_executable() {
    let fx = Fixture::new();
    let base = fx.commit(&[("run.sh", "0")], None);
    let ours = fx.commit(&[("run.sh", "1")], Some(&base));
    let theirs = fx.commit(&[("run.sh", "2")], Some(&base));
    let repo = fx.repo();
    git(&repo, &["update-index", "--chmod=+x", "run.sh"]);
    git(&repo, &["commit", "--quiet", "--amend", "-m", "x"]);
    let theirs_x = git(&repo, &["rev-parse", "HEAD"]);
    assert_ne!(theirs, theirs_x);
    let draft = fx.draft();
    let contested = draft.join(&base, &ours, &theirs_x).unwrap();
    draft.put("run.sh", contested[0].mode(), "3").unwrap();
    let joined = draft.commit(&ours, "joined", &identity()).unwrap();
    let entry = git(fx.store.common_dir(), &["ls-tree", &joined]);
    assert!(entry.starts_with("100755 "), "{entry}");
}

/// A link is never read as a text file.
#[cfg(unix)]
#[test]
fn a_contested_link_is_not_a_plain_file() {
    let fx = Fixture::new();
    let base = fx.commit(&[("a", "0")], None);
    let ours = fx.commit(&[("a", "1")], Some(&base));
    let repo = fx.repo();
    std::fs::remove_file(repo.join("a")).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", repo.join("a")).unwrap();
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "--quiet", "-m", "link"]);
    let theirs = git(&repo, &["rev-parse", "HEAD"]);
    let contested = fx.draft().join(&base, &ours, &theirs).unwrap();
    assert!(!contested[0].is_plain());
}

/// The entry of one file in a tree, and text written over it.
#[test]
fn a_draft_starts_from_a_tree() {
    let fx = Fixture::new();
    let base = fx.commit(&[("src/a[1].rs", "0"), ("src/a1.rs", "1")], None);
    let draft = fx.draft();
    draft.read(&base).unwrap();
    let entry = draft.entry("src/a[1].rs").unwrap().unwrap();
    let blob = git(&fx.repo(), &["rev-parse", &format!("{base}:src/a[1].rs")]);
    assert_eq!(entry.blob.as_str(), blob);
    assert_eq!(draft.entry("missing").unwrap(), None);
    draft.put("src/-new, file", None, "n").unwrap();
    let made = draft.commit(&base, "m", &identity()).unwrap();
    assert_eq!(fx.files(&made), "src/-new, file\nsrc/a1.rs\nsrc/a[1].rs");
}

/// Git's own directory can't get into a tree.
#[test]
fn a_draft_refuses_git_files() {
    let fx = Fixture::new();
    let base = fx.commit(&[("a", "0")], None);
    let draft = fx.draft();
    draft.read(&base).unwrap();
    assert!(draft.put(".git/hooks/pre-commit", None, "x").is_err());
    assert!(draft.put("../a", None, "x").is_err());
}
