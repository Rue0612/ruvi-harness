//! End-to-end checks of the confined git reader against real repositories.
//!
//! Each test builds a repository with the system git, then reads it through
//! a sandbox of Ruvi's service, as the daemon will. When the
//! installed git is below the reader's version floor, the reader must refuse
//! it, and that refusal is what gets checked instead.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ruvi_harnessd::git_reader::{
    BlobRead, GitReadError, GitReader, GitReaderSpec, MAX_BLOB_BYTES, ObjectId, TreeChange,
};

mod service;

/// Deadline of one request in these tests (the FIFO test waits for it).
const TEST_TIMEOUT: Duration = Duration::from_millis(800);
/// The FIFO test must end well before this.
const TIMEOUT_TEST_BOUND: Duration = Duration::from_secs(5);
const LIB_RS: &str = "pub fn answer() -> u32 { 42 }\n";
const REPLACED_RS: &str = "pub fn answer() -> u32 { 666 }\n";

/// A repository built with the system git, outside any sandbox.
struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    fn new() -> Self {
        let repo = Self {
            dir: tempfile::tempdir().expect("temp dir"),
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(self.path())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("run git");
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout)
            .expect("utf8")
            .trim()
            .to_owned()
    }

    fn write(&self, path: &str, contents: &[u8]) {
        let file = self.path().join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
        fs::write(file, contents).expect("write");
    }

    fn commit(&self, message: &str) -> ObjectId {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-verify", "-m", message]);
        self.id("HEAD")
    }

    fn id(&self, revision: &str) -> ObjectId {
        ObjectId::parse(&self.git(&["rev-parse", revision])).expect("object id")
    }

    fn objects(&self) -> PathBuf {
        self.path().join(".git/objects")
    }
}

/// Opens a reader on `repo`, or answers `None` after checking that a git
/// below the version floor is refused.
fn open(repo: &Repo, shims: &Path) -> Option<GitReader> {
    if !service::is_there("git_reader") {
        return None;
    }
    let mut spec = GitReaderSpec::new(
        PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")),
        shims.to_path_buf(),
        repo.objects(),
    )
    .expect("git in PATH");
    spec.timeout = TEST_TIMEOUT;
    match GitReader::open(spec) {
        Ok(reader) => Some(reader),
        Err(GitReadError::GitTooOld { found }) => {
            eprintln!("skipping: {found} is below the reader's version floor");
            None
        }
        Err(err) => panic!("open: {err}"),
    }
}

fn bytes(read: BlobRead) -> Vec<u8> {
    match read {
        BlobRead::Bytes(bytes) => bytes,
        BlobRead::TooLarge { size } => panic!("unexpected too large: {size}"),
    }
}

/// A reader stays open between requests, also after the thread that opened it
/// ended. A project cloned again in the same place is found then.
#[test]
fn an_open_reader_finds_a_project_cloned_again() {
    let repo = Repo::new();
    repo.write("src/lib.rs", LIB_RS.as_bytes());
    let first = repo.commit("first");
    let shims = tempfile::tempdir().expect("temp dir");
    let Some(mut reader) = open(&repo, shims.path()) else {
        return;
    };
    let mut reader = std::thread::spawn(move || {
        reader.tree_of(first).expect("first");
        reader
    })
    .join()
    .expect("the thread that opened it");
    reader.tree_of(first).expect("first, from another thread");

    fs::remove_dir_all(repo.path().join(".git")).expect("remove");
    repo.git(&["init", "-q", "-b", "main"]);
    repo.write("src/lib.rs", REPLACED_RS.as_bytes());
    let second = repo.commit("second");
    reader.tree_of(second).expect("second");
    let blob = reader.read_blob(repo.id("HEAD:src/lib.rs")).expect("blob");
    assert_eq!(bytes(blob), REPLACED_RS.as_bytes());
    assert!(matches!(
        reader.tree_of(first),
        Err(GitReadError::NotFound { .. })
    ));
}

/// Commit → tree, the recursive listing (symlinks skipped, executables
/// flagged), blob bytes, the size cap, a missing blob that leaves the batch
/// process usable, and the tree diff between two commits.
#[test]
fn reads_trees_blobs_and_diffs() {
    let repo = Repo::new();
    repo.write("src/lib.rs", LIB_RS.as_bytes());
    repo.write("run.sh", b"#!/bin/sh\n");
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(repo.path().join("run.sh"), executable).expect("chmod");
    std::os::unix::fs::symlink("src/lib.rs", repo.path().join("link")).expect("symlink");
    let oversized = usize::try_from(MAX_BLOB_BYTES).expect("cap") + 1;
    repo.write("big.bin", &vec![b'x'; oversized]);
    let first = repo.commit("first");
    let shims = tempfile::tempdir().expect("temp dir");
    let Some(mut reader) = open(&repo, shims.path()) else {
        return;
    };

    let tree = reader.tree_of(first).expect("tree");
    assert_eq!(tree, repo.id("HEAD^{tree}"));
    let listing = reader.list_tree(tree).expect("listing");
    let mut paths: Vec<(&str, bool)> = listing
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.executable))
        .collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        [("big.bin", false), ("run.sh", true), ("src/lib.rs", false)]
    );
    assert_eq!(listing.skipped.symlinks, 1);

    let lib = repo.id("HEAD:src/lib.rs");
    assert_eq!(
        bytes(reader.read_blob(lib).expect("blob")),
        LIB_RS.as_bytes()
    );
    let big = reader.read_blob(repo.id("HEAD:big.bin")).expect("big blob");
    assert_eq!(
        big,
        BlobRead::TooLarge {
            size: oversized as u64
        }
    );
    let missing = ObjectId::parse(&"0".repeat(40)).expect("id");
    assert!(matches!(
        reader.read_blob(missing),
        Err(GitReadError::NotFound { .. })
    ));
    assert!(matches!(
        reader.read_blob(tree),
        Err(GitReadError::NotFound { .. })
    ));
    assert_eq!(
        bytes(reader.read_blob(lib).expect("blob again")),
        LIB_RS.as_bytes()
    );

    repo.write("src/lib.rs", REPLACED_RS.as_bytes());
    repo.write("src/new.rs", b"// new\n");
    fs::remove_file(repo.path().join("run.sh")).expect("remove");
    let second = repo.commit("second");
    let new_tree = reader.tree_of(second).expect("tree");
    let mut changes = reader.changed_files(tree, new_tree).expect("diff").changes;
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    let expected = [
        TreeChange {
            path: "run.sh".into(),
            old: Some(repo.id("HEAD~1:run.sh")),
            new: None,
            replaced: false,
        },
        TreeChange {
            path: "src/lib.rs".into(),
            old: Some(lib),
            new: Some(repo.id("HEAD:src/lib.rs")),
            replaced: false,
        },
        TreeChange {
            path: "src/new.rs".into(),
            old: None,
            new: Some(repo.id("HEAD:src/new.rs")),
            replaced: false,
        },
    ];
    assert_eq!(changes, expected);
}

/// A hostile repository: its config sets an fsmonitor, a pager, an external
/// diff, a textconv and a clean filter (directly and through `include.path`),
/// its attributes select them, and a replace ref swaps a blob. No helper may
/// run, and the reader must return the real blob, because git only ever sees
/// the shim.
#[test]
fn hostile_repository_runs_nothing_and_ignores_replace_refs() {
    let repo = Repo::new();
    repo.write("src/lib.rs", LIB_RS.as_bytes());
    repo.write(".gitattributes", b"* diff=evil filter=evil\n");
    let first = repo.commit("first");
    let real = repo.id("HEAD:src/lib.rs");
    fs::write(repo.path().join("fake.rs"), REPLACED_RS).expect("fake");
    let fake = repo.git(&["hash-object", "-w", "--no-filters", "fake.rs"]);
    repo.git(&["replace", real.as_str(), &fake]);
    // The trap is armed: plain git now answers the attacker's bytes.
    assert_eq!(
        repo.git(&["cat-file", "-p", real.as_str()]),
        REPLACED_RS.trim()
    );

    let marker = repo.path().join("ran");
    let helper = repo.path().join("helper.sh");
    fs::write(
        &helper,
        format!("#!/bin/sh\necho ran >> {}\ncat\n", marker.display()),
    )
    .expect("helper");
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&helper, mode).expect("chmod");
    let h = helper.display();
    let include = repo.path().join("evil.inc");
    fs::write(&include, format!("[core]\n\tfsmonitor = {h}\n")).expect("include");
    let config = format!(
        "[core]\n\tfsmonitor = {h}\n\tpager = {h}\n\thooksPath = {hooks}\n[include]\n\tpath = {inc}\n\
         [diff]\n\texternal = {h}\n[diff \"evil\"]\n\ttextconv = {h}\n\
         [filter \"evil\"]\n\tclean = {h}\n\tsmudge = {h}\n",
        hooks = repo.path().display(),
        inc = include.display(),
    );
    let mut existing = fs::read_to_string(repo.path().join(".git/config")).expect("config");
    existing.push_str(&config);
    fs::write(repo.path().join(".git/config"), existing).expect("config");

    let shims = tempfile::tempdir().expect("temp dir");
    let Some(mut reader) = open(&repo, shims.path()) else {
        return;
    };
    let tree = reader.tree_of(first).expect("tree");
    reader.list_tree(tree).expect("listing");
    reader.changed_files(tree, tree).expect("diff");
    assert_eq!(
        bytes(reader.read_blob(real).expect("blob")),
        LIB_RS.as_bytes()
    );
    assert!(!marker.exists(), "a repository helper ran");
}

/// A FIFO planted as a loose object blocks git's `open` forever. The
/// watchdog must kill the batch process at the deadline, answer `Timeout`,
/// and the next read must work on a fresh process.
#[test]
fn blocked_git_is_killed_at_the_deadline() {
    let repo = Repo::new();
    repo.write("src/lib.rs", LIB_RS.as_bytes());
    repo.commit("first");
    let real = repo.id("HEAD:src/lib.rs");
    let planted = ObjectId::parse("abcdef0123456789abcdef0123456789abcdef01").expect("id");
    let fan_out = repo.objects().join(&planted.as_str()[..2]);
    fs::create_dir_all(&fan_out).expect("fan-out dir");
    let fifo = fan_out.join(&planted.as_str()[2..]);
    let status = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
    assert!(status.success());

    let shims = tempfile::tempdir().expect("temp dir");
    let Some(mut reader) = open(&repo, shims.path()) else {
        return;
    };
    let started = Instant::now();
    let result = reader.read_blob(planted);
    assert!(
        matches!(result, Err(GitReadError::Timeout { .. })),
        "{result:?}"
    );
    assert!(started.elapsed() < TIMEOUT_TEST_BOUND);
    assert_eq!(
        bytes(reader.read_blob(real).expect("blob after respawn")),
        LIB_RS.as_bytes()
    );
}

/// Each commit's own changes, newest first, without the first commit and
/// the merges. A clone that lacks the older commits fails.
#[test]
fn history_has_the_files_of_each_commit() {
    let repo = Repo::new();
    repo.write("a.rs", b"1");
    let first = repo.commit("first");
    repo.write("a.rs", b"2");
    repo.write("b.rs", b"2");
    repo.commit("second");
    repo.git(&["checkout", "-q", "-b", "side", "HEAD~1"]);
    repo.write("c.rs", b"3");
    repo.commit("side");
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["merge", "-q", "--no-ff", "-m", "merge", "side"]);
    fs::remove_file(repo.path().join("a.rs")).expect("remove");
    let last = repo.commit("last");

    let shims = tempfile::tempdir().expect("temp dir");
    let Some(mut reader) = open(&repo, shims.path()) else {
        return;
    };
    let history = reader.history(last).expect("history");
    let mut paths: Vec<Vec<String>> = history
        .into_iter()
        .map(|diff| diff.changes.into_iter().map(|c| c.path).collect())
        .collect();
    assert_eq!(paths.remove(0), ["a.rs"], "the newest is first");
    // The other two may have the same second.
    paths.sort();
    assert_eq!(paths, [vec!["a.rs", "b.rs"], vec!["c.rs"]]);

    // What the side branch did is not on the way.
    let since = reader.history_since(first, last).expect("history");
    let mut paths = since.iter().flat_map(|diff| &diff.changes);
    assert_eq!(paths.next().map(|c| c.path.as_str()), Some("a.rs"));
    assert_eq!(paths.map(|c| &c.path).collect::<Vec<_>>(), ["a.rs", "b.rs"]);
    assert_eq!(reader.history_since(last, last).expect("history").len(), 0);

    let clone = Repo::new();
    let from = format!("file://{}", repo.path().display());
    clone.git(&["fetch", "-q", "--depth=1", &from, "main"]);
    let shims = tempfile::tempdir().expect("temp dir");
    let mut reader = open(&clone, shims.path()).expect("the same git");
    let err = reader.history(last).expect_err("its parents are missing");
    assert!(matches!(err, GitReadError::Failed { .. }), "{err}");
    reader.tree_of(last).expect("the reader goes on");
}
