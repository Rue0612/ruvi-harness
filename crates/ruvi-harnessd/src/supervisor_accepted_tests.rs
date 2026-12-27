//! What an agent's files and branch hold after a delivery, on a real
//! repository. The join itself has its own tests, so here it takes one text
//! or fails.

use std::cell::RefCell;
use std::path::Path;
use std::process::Command;

use super::*;
use crate::worktrees::AgentWorktree;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// The agent's files, straight from the disk.
struct Disk<'a> {
    root: &'a Path,
    /// A path whose write fails as if no command could start.
    busy: RefCell<Option<&'static str>>,
}

impl AgentFiles for Disk<'_> {
    fn read(&self, path: &str) -> Result<Option<String>, String> {
        Ok(std::fs::read_to_string(self.root.join(path)).ok())
    }

    fn put(&self, path: &str, _old: Option<&str>, new: Option<&str>) -> Result<(), String> {
        if *self.busy.borrow() == Some(path) {
            return Err(format!("tee{NOT_STARTED}no lease"));
        }
        let file = self.root.join(path);
        match new {
            Some(text) => std::fs::write(file, text),
            None => std::fs::remove_file(file),
        }
        .map_err(|err| err.to_string())
    }
}

/// Reads blobs with git. A join replaces the first line's text.
struct Work<'a>(&'a Path);

impl JoinWork for Work<'_> {
    fn blob(&mut self, blob: ObjectId) -> Result<String, Miss> {
        Ok(git(self.0, &["cat-file", "blob", blob.as_str()]))
    }

    fn join(
        &mut self,
        _path: &str,
        [before, current, after]: [Option<&str>; 3],
    ) -> Result<Text, Miss> {
        let first = |text: Option<&str>| text.and_then(|t| t.lines().next().map(str::to_owned));
        let (before, after) = (first(before), first(after));
        match (current, before, after) {
            // Both sides made the same change.
            (Some(current), _, Some(after)) if current.starts_with(&after) => {
                Ok(Some(current.to_owned()))
            }
            (Some(current), Some(before), Some(after)) if current.starts_with(&before) => {
                Ok(Some(current.replacen(&before, &after, 1)))
            }
            _ => Err(Miss::Held),
        }
    }
}

struct Fixture {
    tmp: tempfile::TempDir,
    store: WorktreeStore,
    agent: AgentWorktree,
}

const A: &str = "fn a() {}\n// two\n// end\n";

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo.join("a.rs"), A).unwrap();
    std::fs::write(repo.join("gone.rs"), "old\n").unwrap();
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "--quiet", "-m", "first"]);
    let store = WorktreeStore::open(&repo, &tmp.path().join("data")).unwrap();
    let agent = store.create("b").unwrap();
    Fixture { tmp, store, agent }
}

impl Fixture {
    fn disk(&self) -> Disk<'_> {
        Disk {
            root: &self.agent.path,
            busy: RefCell::default(),
        }
    }

    fn deliver(&self, disk: &Disk<'_>, files: &[AcceptedFile]) -> (Done, Result<(), String>) {
        let branch = Branch {
            store: &self.store,
            worktree: &self.agent,
            index: self.tmp.path().join("index"),
            identity: Identity {
                name: "h".to_owned(),
                email: "h@example.invalid".to_owned(),
            },
        };
        let mut done = Done::default();
        let mut work = Work(&self.agent.path);
        let ended = put_all(&branch, disk, &mut work, files, &mut done);
        (done, ended)
    }

    fn on_branch(&self, path: &str) -> String {
        git(&self.agent.path, &["show", &format!("HEAD:{path}")])
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.agent.path.join(path), text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.agent.path.join(path)).unwrap()
    }
}

fn file(path: &str, before: Option<&str>, after: Option<&str>) -> AcceptedFile {
    AcceptedFile {
        path: path.to_owned(),
        before: before.map(str::to_owned),
        after: after.map(str::to_owned),
    }
}

/// The agent's uncommitted work gets the change and stays uncommitted; the
/// branch gets the change alone. The user's own edit near it, on the last
/// line, goes nowhere.
#[test]
fn only_the_change_arrives_next_to_the_agents_work() {
    let fx = fixture();
    fx.write("a.rs", "fn a() {}\n// mine\n// end\n");
    let user = |first: &str| format!("{first}\n// two\n// private\n");
    let files = [
        file(
            "a.rs",
            Some(&user("fn a() {}")),
            Some(&user("fn a(x: u8) {}")),
        ),
        file("new.rs", None, Some("new\n")),
        file("gone.rs", Some("old\n"), None),
    ];
    let (done, ended) = fx.deliver(&fx.disk(), &files);
    ended.unwrap();
    assert_eq!(done.count, 3);
    assert_eq!(fx.read("a.rs"), "fn a(x: u8) {}\n// mine\n// end\n");
    assert_eq!(fx.on_branch("a.rs"), "fn a(x: u8) {}\n// two\n// end\n");
    assert_eq!(fx.on_branch("new.rs"), "new\n");
    assert!(!fx.agent.path.join("gone.rs").exists());
    let status = git(&fx.agent.path, &["status", "--porcelain"]);
    assert_eq!(status, " M a.rs\n");
    assert_eq!(
        done.news(|file| format!("  about {}\n", file.path)),
        format!(
            "{NEWS_HEADER}\n- a.rs\n  about a.rs\n- new.rs\n  about new.rs\n- gone.rs\n  about gone.rs\n"
        )
    );

    // The same again changes nothing, and there is nothing to tell.
    let tip = fx.store.tip(&fx.agent.path).unwrap();
    let (done, ended) = fx.deliver(&fx.disk(), &files);
    ended.unwrap();
    assert_eq!(done.news(|_| String::new()), "");
    assert_eq!(fx.store.tip(&fx.agent.path).unwrap(), tip);
}

/// A file that does not join stays as it is everywhere, and the agent is
/// told, without a word of the user's text.
#[test]
fn a_file_that_does_not_join_is_left_alone() {
    let fx = fixture();
    fx.write("a.rs", "rewritten\n");
    let files = [
        file("a.rs", Some(A), Some("fn b() {}\n")),
        file("new.rs", None, Some("new\n")),
    ];
    let (done, ended) = fx.deliver(&fx.disk(), &files);
    ended.unwrap();
    assert_eq!(fx.read("a.rs"), "rewritten\n");
    assert_eq!(fx.on_branch("a.rs"), A);
    assert_eq!(fx.on_branch("new.rs"), "new\n");
    let news = done.news(|_| String::new());
    assert_eq!(
        news,
        format!("{NEWS_HEADER}\n- new.rs\n{HELD_HEADER}\n- a.rs\n")
    );
}

/// Without a place for a command, what got there is told and committed, and
/// the rest waits.
#[test]
fn a_busy_sandbox_leaves_the_rest_for_later() {
    let fx = fixture();
    let files = [
        file("new.rs", None, Some("new\n")),
        file("a.rs", Some(A), Some("fn b() {}\n")),
        file("gone.rs", Some("old\n"), None),
    ];
    let disk = fx.disk();
    *disk.busy.borrow_mut() = Some("a.rs");
    let (done, ended) = fx.deliver(&disk, &files);
    assert!(ended.unwrap_err().contains("no lease"));
    assert_eq!((done.count, done.changed.len(), done.held.len()), (1, 1, 0));
    assert_eq!(fx.on_branch("new.rs"), "new\n");
    *disk.busy.borrow_mut() = None;
    let (done, ended) = fx.deliver(&disk, &files[1..]);
    ended.unwrap();
    assert_eq!(done.count, 2);
    assert_eq!(fx.on_branch("a.rs"), "fn b() {}\n");
}

/// A new `AGENTS.md`, or an agent's settings, never reach one that runs.
#[test]
fn instructions_wait_for_the_next_start() {
    for path in ["AGENTS.md", "docs/CLAUDE.md", ".claude/settings.json"] {
        assert!(waits_for_a_start(path), "{path}");
    }
    for path in ["src/agents.rs", "build.rs", "README.md"] {
        assert!(!waits_for_a_start(path), "{path}");
    }
}

/// Counting wrapper around `Work` to verify contiguous distinct-path batching
/// and sequential splitting on repeated paths.
struct CountingWork<'a> {
    inner: Work<'a>,
    batch_sizes: Vec<usize>,
}

impl JoinWork for CountingWork<'_> {
    fn blob(&mut self, blob: ObjectId) -> Result<String, Miss> {
        self.inner.blob(blob)
    }

    fn join(&mut self, path: &str, sides: [Option<&str>; 3]) -> Result<Text, Miss> {
        self.inner.join(path, sides)
    }

    fn join_batch(
        &mut self,
        requests: &[JoinRequest<'_>],
    ) -> Result<Vec<Result<Text, Miss>>, Miss> {
        self.batch_sizes.push(requests.len());
        requests
            .iter()
            .map(|req| match self.inner.join(req.path, req.sides) {
                Err(Miss::Later(why)) => Err(Miss::Later(why)),
                other => Ok(other),
            })
            .collect()
    }
}

/// Distinct paths batch into one `join_batch` call, while a repeated path
/// starts a new sequential run so ordered updates build on each other.
#[test]
fn put_all_batches_distinct_runs_and_splits_repeated_paths() {
    let fx = fixture();
    fx.write("a.rs", "fn a() {}\n// mine\n// end\n");
    fx.write("gone.rs", "old\n// mine\n");
    let files = [
        file(
            "a.rs",
            Some("fn a() {}\n// two\n// private\n"),
            Some("fn a(x: u8) {}\n// two\n// private\n"),
        ),
        file("gone.rs", Some("old\n"), Some("mid\n")),
        // Repeats `a.rs`: must start a second run building on `fn a(x: u8) {}`.
        file(
            "a.rs",
            Some("fn a(x: u8) {}\n// two\n// private\n"),
            Some("fn a(x: u16) {}\n// two\n// private\n"),
        ),
    ];
    let branch = Branch {
        store: &fx.store,
        worktree: &fx.agent,
        index: fx.tmp.path().join("index-runs"),
        identity: Identity {
            name: "h".to_owned(),
            email: "h@example.invalid".to_owned(),
        },
    };
    let mut done = Done::default();
    let mut work = CountingWork {
        inner: Work(&fx.agent.path),
        batch_sizes: Vec::new(),
    };
    put_all(&branch, &fx.disk(), &mut work, &files, &mut done).unwrap();
    assert_eq!(done.count, 3);
    assert_eq!(
        work.batch_sizes.len(),
        2,
        "expected 2 runs, got {:?}",
        work.batch_sizes
    );
    assert!(
        work.batch_sizes[0] >= 2,
        "first run should batch a.rs and gone.rs together"
    );
    assert_eq!(fx.read("a.rs"), "fn a(x: u16) {}\n// mine\n// end\n");
    assert_eq!(fx.on_branch("a.rs"), "fn a(x: u16) {}\n// two\n// end\n");
    assert_eq!(fx.read("gone.rs"), "mid\n// mine\n");
}

/// A distinct-path run larger than the chunk byte cap flushes in bounded
/// chunks rather than holding every file's contents in memory at once.
#[test]
fn put_run_chunks_by_byte_budget() {
    let fx = fixture();
    fx.write("a.rs", "fn a() {}\n// mine\n// end\n");
    fx.write("gone.rs", "old\n// mine\n");
    let files = [
        file(
            "a.rs",
            Some("fn a() {}\n// two\n// private\n"),
            Some("fn a(x: u8) {}\n// two\n// private\n"),
        ),
        file("gone.rs", Some("old\n"), Some("mid\n")),
    ];
    let tip = fx.store.tip(&fx.agent.path).unwrap();
    let draft = TreeDraft::new(&fx.store, fx.tmp.path().join("index-chunk")).unwrap();
    draft.read(&tip).unwrap();
    let mut done = Done::default();
    let mut count = 0;
    let mut work = CountingWork {
        inner: Work(&fx.agent.path),
        batch_sizes: Vec::new(),
    };
    let later = batch::put_run_with_limit(
        &draft,
        &fx.disk(),
        &mut work,
        &files,
        &mut done,
        &mut count,
        1,
    );
    assert_eq!(later, None);
    assert_eq!(count, 2);
    assert_eq!(
        work.batch_sizes.len(),
        2,
        "1-byte cap must flush each file in its own chunk, got {:?}",
        work.batch_sizes
    );
    assert_eq!(fx.read("a.rs"), "fn a(x: u8) {}\n// mine\n// end\n");
    assert_eq!(fx.read("gone.rs"), "mid\n// mine\n");
}
