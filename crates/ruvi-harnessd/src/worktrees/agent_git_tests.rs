//! What a sandboxed worktree's own git directory holds, on real repositories.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{AgentGit, LINK_FILE, PACK_DIR};
use crate::worktrees::{AgentWorktree, Identity, WorktreeStore};

const REMOTE: &str = "https://example.invalid/project.git";

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
    store: WorktreeStore,
}

fn run(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (
        out.status.success(),
        String::from_utf8_lossy(&text).trim_end().to_owned(),
    )
}

fn git(dir: &Path, args: &[&str]) -> String {
    let (ok, text) = run(dir, args);
    assert!(ok, "git {args:?}: {text}");
    text
}

fn commit(dir: &Path, files: &[(&str, &str)]) -> String {
    for (path, text) in files {
        std::fs::write(dir.join(path), text).unwrap();
    }
    git(dir, &["add", "--all"]);
    git(dir, &["commit", "--quiet", "-m", "c"]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A repository with two commits; `init` adds arguments to `git init`.
fn fixture(init: &[&str]) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &[&["init", "--quiet", "-b", "main"], init].concat());
    git(&repo, &["remote", "add", "origin", REMOTE]);
    commit(&repo, &[("a.txt", "first\n"), ("kept.txt", "kept\n")]);
    commit(&repo, &[("a.txt", "second\n")]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    Fixture { tmp, repo, store }
}

impl Fixture {
    fn agent(&self) -> (AgentWorktree, AgentGit) {
        let agent = self.store.create("agent").unwrap();
        let own = AgentGit::new(self.tmp.path().join(format!("{}-git", agent.id)));
        self.sync(&agent, &own);
        (agent, own)
    }

    fn sync(&self, agent: &AgentWorktree, own: &AgentGit) {
        self.store
            .sync_agent_git(&agent.path, &agent.branch, own)
            .unwrap();
    }

    fn checkpoint(&self, agent: &AgentWorktree) {
        let identity = Identity {
            name: "h".to_owned(),
            email: "h@example.invalid".to_owned(),
        };
        let made = self.store.checkpoint(&agent.id, "step", &identity).unwrap();
        assert!(made.is_some());
    }

    /// Whether `own` has the object `name` of the repository.
    fn has(&self, own: &AgentGit, name: &str) -> bool {
        let id = git(&self.repo, &["rev-parse", name]);
        run(own.zone().dir, &["cat-file", "-e", &id]).0
    }
}

/// Git as the agent runs it: `own` in place of the worktree's `.git`.
fn seen(agent: &AgentWorktree, own: &AgentGit, args: &[&str]) -> String {
    let git_dir = format!("--git-dir={}", own.zone().dir.display());
    let work_tree = format!("--work-tree={}", agent.path.display());
    let all = [&[git_dir.as_str(), work_tree.as_str()], args].concat();
    let text = git(&agent.path, &all);
    git(own.zone().dir, &["fsck", "--strict", "--no-dangling"]);
    text
}

#[test]
fn holds_only_the_version_the_work_started_from() {
    let fx = fixture(&[]);
    let other = fx.store.create("other").unwrap();
    std::fs::write(other.path.join("a.txt"), "other\n").unwrap();
    fx.checkpoint(&other);
    let (agent, own) = fx.agent();

    assert!(fx.has(&own, "HEAD:a.txt"));
    assert!(!fx.has(&own, "HEAD~1"));
    assert!(!fx.has(&own, "HEAD~1:a.txt"));
    assert!(!fx.has(&own, &other.branch));
    assert!(!fx.has(&own, &format!("{}:a.txt", other.branch)));
    assert_eq!(seen(&agent, &own, &["remote"]), "");
    assert_eq!(seen(&agent, &own, &["rev-list", "--count", "HEAD"]), "1");
    let refs = seen(&agent, &own, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, format!("refs/heads/{}", agent.branch));
    let config = std::fs::read_to_string(own.zone().dir.join("config")).unwrap();
    assert!(!config.contains(REMOTE), "{config}");
    let link = std::fs::read_to_string(own.zone().link).unwrap();
    assert_eq!(link, format!("gitdir: {}\n", own.zone().dir.display()));
}

#[test]
fn shows_the_same_changes_and_ids_as_the_worktree() {
    let fx = fixture(&[]);
    let (agent, own) = fx.agent();
    assert_eq!(seen(&agent, &own, &["status", "--porcelain"]), "");
    std::fs::write(agent.path.join("a.txt"), "changed\n").unwrap();
    std::fs::write(agent.path.join("new.txt"), "new\n").unwrap();
    for args in [&["status", "--porcelain", "--branch"][..], &["diff"]] {
        assert_eq!(seen(&agent, &own, args), git(&agent.path, args));
    }
    assert_eq!(
        seen(&agent, &own, &["rev-parse", "HEAD"]),
        git(&agent.path, &["rev-parse", "HEAD"])
    );
}

/// The second checkpoint brings back a file's text from before the agent
/// started, which its git directory never had.
#[test]
fn checkpoints_are_added() {
    let fx = fixture(&[]);
    // Bitmaps know all of the history, and must not make git skip that text.
    git(&fx.repo, &["repack", "-adbq"]);
    git(&fx.repo, &["commit-graph", "write", "--reachable"]);
    let (agent, own) = fx.agent();
    for text in ["step one\n", "first\n"] {
        std::fs::write(agent.path.join("a.txt"), text).unwrap();
        fx.checkpoint(&agent);
        fx.sync(&agent, &own);
        assert_eq!(seen(&agent, &own, &["status", "--porcelain"]), "");
        assert_eq!(
            format!("{}\n", seen(&agent, &own, &["show", "HEAD:a.txt"])),
            text
        );
    }
    assert_eq!(seen(&agent, &own, &["rev-list", "--count", "HEAD"]), "3");
    assert!(!fx.has(&own, "HEAD~1"));
}

/// Joining other work starts the history over: none of the commits that came
/// with it get in, only the files they left.
#[test]
fn a_merge_or_rebase_starts_over() {
    for join in ["merge", "rebase"] {
        let fx = fixture(&[]);
        let (agent, own) = fx.agent();
        commit(&agent.path, &[("agent.txt", "agent\n")]);
        fx.sync(&agent, &own);
        commit(&fx.repo, &[("b.txt", "between\n")]);
        commit(&fx.repo, &[("b.txt", "after\n")]);
        git(&agent.path, &[join, "--quiet", "main"]);
        fx.sync(&agent, &own);

        assert!(fx.has(&own, "HEAD:b.txt"), "{join}");
        assert!(!fx.has(&own, "HEAD"), "{join}");
        assert!(!fx.has(&own, "HEAD~1:b.txt"), "{join}");
        assert_eq!(seen(&agent, &own, &["rev-list", "--count", "HEAD"]), "1");
        assert_eq!(seen(&agent, &own, &["status", "--porcelain"]), "");
        let packs = std::fs::read_dir(own.zone().dir.join(PACK_DIR)).unwrap();
        let packs = packs.flatten().map(|e| e.path());
        assert_eq!(
            packs
                .filter(|p| p.extension().is_some_and(|e| e == "pack"))
                .count(),
            1,
            "{join}"
        );
    }
}

/// Changes the user staged in the worktree are not in the agent's objects.
#[test]
fn staged_changes_show_as_changes() {
    let fx = fixture(&[]);
    let agent = fx.store.create("agent").unwrap();
    std::fs::write(agent.path.join("a.txt"), "staged\n").unwrap();
    git(&agent.path, &["add", "a.txt"]);
    let own = AgentGit::new(fx.tmp.path().join("own"));
    fx.sync(&agent, &own);
    assert!(seen(&agent, &own, &["diff"]).contains("+staged"));
}

#[test]
fn repository_formats_show_a_clean_worktree() {
    let clean = |fx: &Fixture, what: &str| {
        let (agent, own) = fx.agent();
        assert_eq!(seen(&agent, &own, &["status", "--porcelain"]), "", "{what}");
    };
    clean(&fixture(&["--object-format=sha256"]), "sha256");

    let crlf = fixture(&[]);
    git(&crlf.repo, &["config", "core.autocrlf", "true"]);
    clean(&crlf, "line endings");

    let split = fixture(&[]);
    git(&split.repo, &["config", "core.splitIndex", "true"]);
    clean(&split, "split index");

    let sparse = fixture(&[]);
    std::fs::create_dir_all(sparse.repo.join("out/deep")).unwrap();
    commit(&sparse.repo, &[("out/deep/file", "x\n")]);
    git(
        &sparse.repo,
        &["sparse-checkout", "set", "--sparse-index", "in"],
    );
    clean(&sparse, "sparse checkout");
}

/// Only settings about how files compare are copied, with known values.
#[test]
fn copies_only_file_settings() {
    let listing = b"core.autocrlf\ninput\0core.eol\nCRLF\0core.filemode\nx\n[include]\0\
                    core.editor\ntrue\0remote.origin.url\nlf\0core.bare\nfalse\0";
    assert_eq!(
        super::file_settings(listing),
        "[core]\n\tlogallrefupdates = false\n\tautocrlf = input\n\teol = crlf\n"
    );
}

/// A creation that stopped halfway is done again.
#[test]
fn an_unfinished_directory_is_completed() {
    let fx = fixture(&[]);
    let (agent, own) = fx.agent();
    std::fs::remove_file(own.root.join(LINK_FILE)).unwrap();
    std::fs::remove_dir_all(own.zone().dir.join("refs")).unwrap();
    fx.sync(&agent, &own);
    assert_eq!(seen(&agent, &own, &["status", "--porcelain"]), "");
}
