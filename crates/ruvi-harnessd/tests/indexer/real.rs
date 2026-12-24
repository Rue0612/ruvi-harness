//! The real `ruvi-harness-indexer`, confined the way the daemon runs it.
//!
//! The helper is the one `cargo test --workspace` builds next to this test's
//! directory. When it is missing (a `-p ruvi-harnessd` run), these checks are
//! skipped, except in CI, where they must run.

use std::cell::Cell;
use std::path::PathBuf;

use ruvi_harnessd::cartography::IndexerSandbox;

/// Set by CI runners; a missing helper there is a failure, not a skip.
const CI_ENV: &str = "CI";
/// A `bwrap` path for checks that build a command without running it.
const PLACEHOLDER_BWRAP: &str = "/usr/bin/bwrap";

/// Runs every real-helper check, or explains why they were skipped.
pub fn run_all() {
    policy_reads_only_loaders_and_the_helper();
    #[cfg(target_os = "linux")]
    {
        let Some(sandbox) = sandbox() else {
            return;
        };
        linux::indexes_blobs_in_the_sandbox(&sandbox);
        super::parallel::a_crash_skips_only_the_hostile_file(&sandbox);
        linux::indexes_a_tree_and_reuses_the_cache(&sandbox);
        linux::cached_tree_does_not_wait_for_blocked_indexer(&sandbox);
    }
}

/// The helper next to the `deps` directory that holds this test.
fn helper_path() -> PathBuf {
    let exe = std::env::current_exe().expect("test executable");
    let deps = exe.parent().expect("deps directory");
    deps.parent()
        .expect("target directory")
        .join(ruvi_harnessd::cartography::INDEXER_PROGRAM_NAME)
}

/// The daemon's trampoline and the built helper, if there is one.
#[cfg_attr(
    not(target_os = "linux"),
    expect(dead_code, reason = "used only by Linux bubblewrap integration tests")
)]
fn sandbox() -> Option<IndexerSandbox> {
    let trampoline = PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd"));
    let Some(helper) = ruvi_harnessd::cartography::find_indexer(&trampoline) else {
        assert!(
            std::env::var_os(CI_ENV).is_none(),
            "ruvi-harness-indexer was not built next to ruvi-harnessd"
        );
        eprintln!("skipping real-helper checks: run `cargo test --workspace`");
        return None;
    };
    let Some(bubblewrap) =
        ruvi_harness_sandbox::Bubblewrap::find(std::env::var_os("PATH").as_deref())
    else {
        assert!(std::env::var_os(CI_ENV).is_none(), "bwrap is not installed");
        eprintln!("skipping real-helper checks: bwrap is not installed");
        return None;
    };
    Some(IndexerSandbox {
        bubblewrap,
        trampoline,
        helper,
    })
}

/// The helper may read and run only the loader directories and itself, and
/// may write nothing and reach no network.
fn policy_reads_only_loaders_and_the_helper() {
    let helper = helper_path();
    let sandbox = IndexerSandbox {
        bubblewrap: ruvi_harness_sandbox::Bubblewrap::at(PathBuf::from(PLACEHOLDER_BWRAP)),
        trampoline: PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")),
        helper: helper.clone(),
    };
    let command = sandbox.command();
    assert_eq!(command.get_program(), PLACEHOLDER_BWRAP);
    let args: Vec<_> = command.get_args().collect();
    for option in ["--unshare-all", "--disable-userns"] {
        assert!(args.contains(&option.as_ref()), "{option}");
    }
    assert!(!args.contains(&"--share-net".as_ref()));
    assert_eq!(args.last().copied(), Some(helper.as_os_str()));
    let policy = sandbox.policy();
    assert_eq!(policy.write, Vec::<PathBuf>::new());
    assert!(!policy.network);
    assert!(policy.proxy_socket.is_none());
    assert_eq!(policy.read, policy.execute);
    assert_eq!(policy.read.last(), Some(&helper));
    for dir in &policy.read[..policy.read.len() - 1] {
        assert!(
            ruvi_harness_sandbox::LOADER_DIRS
                .iter()
                .any(|loader| dir == &PathBuf::from(loader)),
            "{}",
            dir.display()
        );
    }
    assert_eq!(
        policy.limits.cpu_secs,
        Some(ruvi_harnessd::cartography::INDEXER_CPU_SECS)
    );
    assert_eq!(
        policy.limits.nofile,
        Some(ruvi_harnessd::cartography::INDEXER_NOFILE)
    );
    let command = sandbox.command();
    assert_eq!(command.get_envs().len(), 0, "environment is cleared");
}

/// Counts how many helper processes a closure started.
#[cfg_attr(
    not(target_os = "linux"),
    expect(dead_code, reason = "used only by Linux bubblewrap integration tests")
)]
struct Launches<'a> {
    sandbox: &'a IndexerSandbox,
    count: Cell<usize>,
}

#[cfg_attr(
    not(target_os = "linux"),
    expect(dead_code, reason = "used only by Linux bubblewrap integration tests")
)]
impl Launches<'_> {
    fn launch(&self) -> std::process::Command {
        self.count.set(self.count.get() + 1);
        self.sandbox.command()
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::Cell;
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use std::sync::mpsc;
    use std::time::Duration;

    use collective::cartography::blast::DEFAULT_BLAST_DEPTH;
    use collective::cartography::refs::{RefKind, SymbolRef};
    use collective::cartography::symbol::SymbolKind;
    use ruvi_harnessd::cartography::{
        BlobIndex, DEFAULT_BLOB_TIMEOUT, DEFAULT_CACHE_BYTES, FileIndex, Indexer, IndexerSandbox,
        SharedBlobCache, SkipCause, index_blobs, index_tree,
    };
    use ruvi_harnessd::git_reader::{GitReadError, GitReader, GitReaderSpec, ObjectId};

    use super::Launches;

    const LIB_RS: &str = "pub fn answer() -> u32 {\n    42\n}\n\npub struct Point;\n";
    const CHANGED_RS: &str = "pub fn answer() -> u32 {\n    7\n}\n\npub struct Point;\n";
    const MAIN_RS: &str = "fn main() {}\n";
    const USER_RS: &str = "pub fn call() -> u32 {\n    crate::answer()\n}\n";
    const CHECKS_RS: &str =
        "use root_demo::answer;\n\n#[test]\nfn checks() {\n    assert_eq!(answer(), 42);\n}\n";
    const MANIFEST: &str = "[package]\nname = \"root-demo\"\n";
    const BROKEN_RS: &str = "pub fn broken( {\n";
    const CALLER_RS: &str = "use crate::lib::answer as reply;\nfn main() { reply(); }\n";

    fn names(index: &BlobIndex) -> Vec<(String, SymbolKind)> {
        match index {
            BlobIndex::Symbols { symbols, .. } => symbols
                .iter()
                .map(|r| (r.qualname.clone(), r.kind))
                .collect(),
            BlobIndex::Skipped(cause) => panic!("skipped: {cause:?}"),
        }
    }

    /// Valid Rust gives its symbols and a parse error is skipped, through
    /// the confined helper.
    pub fn indexes_blobs_in_the_sandbox(sandbox: &IndexerSandbox) {
        let launches = Launches {
            sandbox,
            count: Cell::new(0),
        };
        let answers = index_blobs(
            &|| launches.launch(),
            &[
                LIB_RS.as_bytes(),
                BROKEN_RS.as_bytes(),
                CALLER_RS.as_bytes(),
            ],
            DEFAULT_BLOB_TIMEOUT,
        )
        .expect("batch");
        assert_eq!(
            names(&answers[0]),
            [
                ("answer".to_owned(), SymbolKind::Fn),
                ("Point".to_owned(), SymbolKind::Struct)
            ]
        );
        // The real helper says where the parser stopped: line 1 of BROKEN_RS.
        assert!(
            matches!(answers[1], BlobIndex::Skipped(SkipCause::ParseError(at)) if at.line == 1),
            "{:?}",
            answers[1]
        );
        let BlobIndex::Symbols { refs, .. } = &answers[2] else {
            panic!("caller skipped: {:?}", answers[2]);
        };
        assert_eq!(
            refs.refs,
            [SymbolRef {
                from: 0,
                kind: RefKind::Calls,
                path: vec!["reply".to_owned()],
            }]
        );
        assert_eq!(refs.imports.len(), 1);
        assert_eq!(refs.imports[0].alias, "reply");
        assert_eq!(launches.count.get(), 1);
    }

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

        fn write(&self, path: &str, contents: &str) {
            let file = self.path().join(path);
            fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
            fs::write(file, contents).expect("write");
        }

        fn commit(&self, message: &str) -> ObjectId {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--no-verify", "-m", message]);
            ObjectId::parse(&self.git(&["rev-parse", "HEAD"])).expect("object id")
        }
    }

    fn file_symbols(index: &FileIndex) -> usize {
        match index {
            FileIndex::Symbols { symbols, .. } => symbols.symbols().len(),
            FileIndex::Skipped(cause) => panic!("skipped: {cause:?}"),
        }
    }

    /// A tree is indexed file by file; an unchanged blob in the next commit
    /// comes from the cache, so only the changed one reaches a helper.
    pub fn indexes_a_tree_and_reuses_the_cache(sandbox: &IndexerSandbox) {
        let repo = Repo::new();
        repo.write("src/lib.rs", LIB_RS);
        repo.write("src/main.rs", MAIN_RS);
        repo.write("src/broken.rs", BROKEN_RS);
        repo.write("src/user.rs", USER_RS);
        repo.write("tests/checks.rs", CHECKS_RS);
        repo.write("Cargo.toml", MANIFEST);
        repo.write("README.md", "# test\n");
        std::os::unix::fs::symlink("src/lib.rs", repo.path().join("link.rs")).expect("symlink");
        let first = repo.commit("first");
        repo.write("src/lib.rs", CHANGED_RS);
        let second = repo.commit("second");

        let shims = tempfile::tempdir().expect("temp dir");
        let spec = GitReaderSpec::new(
            sandbox.trampoline.clone(),
            shims.path().to_path_buf(),
            repo.path().join(".git/objects"),
        )
        .expect("git and bwrap in PATH");
        let mut reader = match GitReader::open(spec) {
            Ok(reader) => reader,
            Err(GitReadError::GitTooOld { found }) => {
                eprintln!("skipping tree check: {found} is below the reader's version floor");
                return;
            }
            Err(err) => panic!("open: {err}"),
        };
        let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
        let launches = Launches {
            sandbox,
            count: Cell::new(0),
        };
        let launch = || launches.launch();

        let tree = reader.tree_of(first).expect("tree");
        let index = index_tree(
            &mut Indexer {
                reader: &mut reader,
                cache: &cache,
                launch: &launch,
                timeout: DEFAULT_BLOB_TIMEOUT,
            },
            tree,
        )
        .expect("index");
        assert_eq!(
            index.files.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "src/broken.rs",
                "src/lib.rs",
                "src/main.rs",
                "src/user.rs",
                "tests/checks.rs"
            ]
        );
        assert_eq!(file_symbols(&index.files["src/lib.rs"]), 2);
        assert_eq!(file_symbols(&index.files["src/main.rs"]), 1);
        assert!(matches!(
            index.files["src/broken.rs"],
            FileIndex::Skipped(SkipCause::ParseError(_))
        ));
        assert_eq!(index.other_files, 2);
        assert_eq!(index.skipped.symlinks, 1);
        assert_eq!(launches.count.get(), 1);
        assert_eq!(cache.len(), 5);
        let old_graph = index.graph();
        let answer = old_graph.find("src/lib.rs", "answer");
        let radius = old_graph.blast_radius(&answer, DEFAULT_BLAST_DEPTH);
        let users: Vec<_> = radius
            .affected
            .keys()
            .map(|node| old_graph.key(*node).expect("node").qualname)
            .collect();
        assert_eq!(users, ["call", "checks"], "`tests/` by the crate's name");

        let tree = reader.tree_of(second).expect("tree");
        let index = index_tree(
            &mut Indexer {
                reader: &mut reader,
                cache: &cache,
                launch: &launch,
                timeout: DEFAULT_BLOB_TIMEOUT,
            },
            tree,
        )
        .expect("index");
        assert_eq!(file_symbols(&index.files["src/lib.rs"]), 2);
        assert_eq!(launches.count.get(), 2, "only the changed blob was parsed");
        assert_eq!(cache.len(), 6);
        let diff = old_graph.arch_diff(&index.graph());
        let changed: Vec<_> = diff
            .changed_symbols
            .iter()
            .map(|key| key.qualname.as_str())
            .collect();
        assert_eq!(changed, ["answer"]);
        assert_eq!(diff.added_edges.len() + diff.removed_edges.len(), 0);
    }

    /// A cached `index_tree` completes while another `index_tree` is blocked
    /// inside its helper launch on a cache miss.
    pub fn cached_tree_does_not_wait_for_blocked_indexer(sandbox: &IndexerSandbox) {
        let repo = Repo::new();
        repo.write("src/lib.rs", LIB_RS);
        let first = repo.commit("first");
        repo.write("src/lib.rs", CHANGED_RS);
        let second = repo.commit("second");

        let shims = tempfile::tempdir().expect("temp dir");
        let spec = GitReaderSpec::new(
            sandbox.trampoline.clone(),
            shims.path().to_path_buf(),
            repo.path().join(".git/objects"),
        )
        .expect("git and bwrap in PATH");
        let mut reader = match GitReader::open(spec.clone()) {
            Ok(reader) => reader,
            Err(GitReadError::GitTooOld { found }) => {
                eprintln!("skipping concurrent check: {found} is below the reader's version floor");
                return;
            }
            Err(err) => panic!("open: {err}"),
        };
        let first_tree = reader.tree_of(first).expect("first tree");
        let second_tree = reader.tree_of(second).expect("second tree");
        let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
        let launch = || sandbox.command();
        let _ = index_tree(
            &mut Indexer {
                reader: &mut reader,
                cache: &cache,
                launch: &launch,
                timeout: DEFAULT_BLOB_TIMEOUT,
            },
            first_tree,
        )
        .expect("warm first tree");

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (hit_done_tx, hit_done_rx) = mpsc::channel();
        let timeout = Duration::from_secs(5);

        std::thread::scope(|scope| {
            let cache_miss = &cache;
            let spec_miss = spec.clone();
            let miss = scope.spawn(move || {
                let mut miss_reader = GitReader::open(spec_miss).expect("miss reader");
                let blocked_launch = || {
                    entered_tx.send(()).expect("signal helper entry");
                    release_rx.recv_timeout(timeout).expect("release helper");
                    sandbox.command()
                };
                index_tree(
                    &mut Indexer {
                        reader: &mut miss_reader,
                        cache: cache_miss,
                        launch: &blocked_launch,
                        timeout: DEFAULT_BLOB_TIMEOUT,
                    },
                    second_tree,
                )
                .expect("second tree")
            });

            entered_rx
                .recv_timeout(timeout)
                .expect("miss thread entered launch");

            let cache_hit = &cache;
            let spec_hit = spec.clone();
            let hit = scope.spawn(move || {
                let mut hit_reader = GitReader::open(spec_hit).expect("hit reader");
                let no_launch = || -> Command { panic!("cached tree must not launch helper") };
                let index = index_tree(
                    &mut Indexer {
                        reader: &mut hit_reader,
                        cache: cache_hit,
                        launch: &no_launch,
                        timeout: DEFAULT_BLOB_TIMEOUT,
                    },
                    first_tree,
                )
                .expect("cached first tree");
                hit_done_tx.send(()).expect("signal hit done");
                index
            });

            let hit_done = hit_done_rx.recv_timeout(timeout);
            let _ = release_tx.send(());
            assert!(
                hit_done.is_ok(),
                "cached index_tree blocked behind active helper"
            );
            assert_eq!(
                file_symbols(&hit.join().expect("hit").files["src/lib.rs"]),
                2
            );
            assert_eq!(
                file_symbols(&miss.join().expect("miss").files["src/lib.rs"]),
                2
            );
        });
    }
}
