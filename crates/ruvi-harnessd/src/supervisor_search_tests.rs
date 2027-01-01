use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use collective::cartography::names::CrateNames;
use collective::cartography::refs::FileRefs;
use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
use collective::memory::anchor::TaggedHash;

use super::{Reading, SearchParams, Supervisor};
use crate::cartography::{BuildCode, CommittedLinks, FileIndex, TreeIndex, TreeReader};
use crate::config::HarnessConfig;
use crate::git_reader::{
    BlobRead, GitReadError, ObjectId, ObjectReader, Skipped, TitledCommit, TreeChange, TreeDiff,
    TreeFile, TreeListing,
};
use crate::supervisor::{REVIEW_ERROR, RpcError};
use crate::worktrees::WorktreeStore;

const HASH: &str = "sha256-ast1:3333333333333333333333333333333333333333333333333333333333333333";

fn oid(n: u32) -> ObjectId {
    ObjectId::parse(&format!("{n:040x}")).expect("oid")
}

fn init_git_repo(dir: &Path) {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=t@e"])
            .args(args)
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?} failed: {out:?}");
    };
    run(&["init", "-b", "main"]);
    fs::write(dir.join("README.md"), "seed\n").expect("write seed");
    run(&["add", "README.md"]);
    run(&["commit", "-m", "initial"]);
}

struct CountingReader {
    commits: HashMap<ObjectId, ObjectId>,
    blobs: HashMap<ObjectId, String>,
    diff: TreeDiff,
    head_listing: TreeListing,
    tree_of_calls: usize,
    read_blob_calls: usize,
    list_tree_calls: usize,
    changed_files_calls: usize,
}

fn file_entry(path: &str, name: String, end: u32) -> FileIndex {
    let record = SymbolRecord {
        qualname: name,
        kind: SymbolKind::Fn,
        hash: TaggedHash::parse(HASH).expect("hash"),
        lines: LineSpan { start: 1, end },
    };
    FileIndex::Symbols {
        symbols: FileSymbols::new(path.to_owned(), vec![record]).expect("symbols"),
        refs: FileRefs::default(),
    }
}

fn tree_index(tree: ObjectId, files: BTreeMap<String, FileIndex>) -> TreeIndex {
    TreeIndex {
        tree,
        files,
        crates: CrateNames::new(),
        build_code: BuildCode::default(),
        other_files: 0,
        skipped: Skipped::default(),
    }
}

impl CountingReader {
    fn synthetic(
        file_count: usize,
        body_lines: usize,
    ) -> (Self, ObjectId, ObjectId, TreeIndex, TreeIndex) {
        let (base_commit, head_commit, base_tree, head_tree) = (oid(1), oid(2), oid(11), oid(12));
        let commits = HashMap::from([(base_commit, base_tree), (head_commit, head_tree)]);
        let mut blobs = HashMap::new();
        let mut changes = Vec::with_capacity(file_count);
        let mut head_files = Vec::with_capacity(file_count);
        let (mut base_files, mut head_idx_files) = (BTreeMap::new(), BTreeMap::new());

        for i in 0..file_count {
            let path = format!("src/mod_{i:03}.rs");
            let old_blob = oid(1000 + u32::try_from(i * 2).expect("u32"));
            let new_blob = oid(1000 + u32::try_from(i * 2 + 1).expect("u32"));
            let old_text = format!("pub fn work_{i}(x: u32) -> u32 {{\n    x + 1\n}}\n");
            let mut new_text = format!("pub fn work_{i}(x: u32) -> u32 {{\n");
            for line in 0..body_lines {
                use std::fmt::Write as _;
                let _ = writeln!(new_text, "    let v_{line} = x.wrapping_add({i} + {line});");
            }
            if i == 0 {
                new_text.push_str("    let token = \"alpha_secret_token_value\";\n");
            } else if i == 1 {
                new_text.push_str("    let token = \"beta_envrc_secret_value\";\n");
            }
            new_text.push_str("    x + 2\n}\n");

            blobs.insert(old_blob, old_text);
            blobs.insert(new_blob, new_text);
            changes.push(TreeChange {
                path: path.clone(),
                old: Some(old_blob),
                new: Some(new_blob),
                replaced: false,
            });
            head_files.push(TreeFile {
                path: path.clone(),
                blob: new_blob,
                executable: false,
            });
            let head_end = u32::try_from(body_lines + 4).expect("u32");
            base_files.insert(path.clone(), file_entry(&path, format!("work_{i}"), 3));
            head_idx_files.insert(
                path.clone(),
                file_entry(&path, format!("work_{i}"), head_end),
            );
        }

        let reader = Self {
            commits,
            blobs,
            diff: TreeDiff {
                changes,
                ..TreeDiff::default()
            },
            head_listing: TreeListing {
                files: head_files,
                ..TreeListing::default()
            },
            tree_of_calls: 0,
            read_blob_calls: 0,
            list_tree_calls: 0,
            changed_files_calls: 0,
        };
        (
            reader,
            base_commit,
            head_commit,
            tree_index(base_tree, base_files),
            tree_index(head_tree, head_idx_files),
        )
    }

    fn total_ops(&self) -> usize {
        self.tree_of_calls + self.read_blob_calls + self.list_tree_calls + self.changed_files_calls
    }
}

impl ObjectReader for CountingReader {
    fn tree_of(&mut self, commit: ObjectId) -> Result<ObjectId, GitReadError> {
        self.tree_of_calls += 1;
        self.commits
            .get(&commit)
            .copied()
            .ok_or_else(|| GitReadError::Failed {
                command: "tree_of",
                detail: "unknown commit".to_owned(),
            })
    }

    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        self.read_blob_calls += 1;
        self.blobs.get(&blob).map_or_else(
            || {
                Err(GitReadError::Failed {
                    command: "read_blob",
                    detail: "unknown blob".to_owned(),
                })
            },
            |text| Ok(BlobRead::Bytes(text.as_bytes().to_vec())),
        )
    }

    fn list_tree(&mut self, _: ObjectId) -> Result<TreeListing, GitReadError> {
        self.list_tree_calls += 1;
        Ok(self.head_listing.clone())
    }

    fn changed_files(&mut self, _: ObjectId, _: ObjectId) -> Result<TreeDiff, GitReadError> {
        self.changed_files_calls += 1;
        Ok(self.diff.clone())
    }

    fn history(&mut self, _: ObjectId) -> Result<Vec<TreeDiff>, GitReadError> {
        Ok(Vec::new())
    }
    fn history_since(&mut self, _: ObjectId, _: ObjectId) -> Result<Vec<TreeDiff>, GitReadError> {
        Ok(Vec::new())
    }
    fn titles(&mut self, _: ObjectId, _: ObjectId) -> Result<Vec<TitledCommit>, GitReadError> {
        Ok(Vec::new())
    }
}

impl TreeReader for CountingReader {
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        ObjectReader::list_tree(self, tree)
    }
    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        ObjectReader::read_blob(self, blob)
    }
}

struct TestFx {
    _dir: tempfile::TempDir,
    store: WorktreeStore,
    sup: Supervisor,
    reader: CountingReader,
    objects_dir: PathBuf,
    req: SearchParams,
    files: usize,
    lines: usize,
    max_tokens: usize,
}

impl TestFx {
    fn new(files: usize, lines: usize, max_tokens: usize) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let (repo, data) = (dir.path().join("repo"), dir.path().join("data"));
        fs::create_dir_all(&repo).expect("repo");
        fs::create_dir_all(&data).expect("data");
        init_git_repo(&repo);
        let store = WorktreeStore::open(&repo, &data).expect("open store");
        let objects_dir = store.objects()[0].clone();
        let (sup, reader, req) =
            Self::build_sup(&data, &repo, &objects_dir, files, lines, max_tokens);
        Self {
            _dir: dir,
            store,
            sup,
            reader,
            objects_dir,
            req,
            files,
            lines,
            max_tokens,
        }
    }

    fn build_sup(
        data: &Path,
        repo: &Path,
        objects_dir: &Path,
        files: usize,
        lines: usize,
        max_tokens: usize,
    ) -> (Supervisor, CountingReader, SearchParams) {
        let cfg = HarnessConfig {
            max_search_tokens: max_tokens,
            ..HarnessConfig::default()
        };
        let sup = Supervisor::with_config(data, cfg);
        let (reader, base, head, base_idx, head_idx) = CountingReader::synthetic(files, lines);
        let tree_cache = sup.cartography.links.for_repo(objects_dir);
        let _ = tree_cache.insert(None, CommittedLinks::from_tree(base_idx));
        let _ = tree_cache.insert(None, CommittedLinks::from_tree(head_idx));
        let req = SearchParams {
            repo_path: repo.to_path_buf(),
            id: "agent-1".to_owned(),
            base: base.as_str().to_owned(),
            head: head.as_str().to_owned(),
            from: 0,
        };
        (sup, reader, req)
    }

    fn read(&mut self) -> Result<Reading, RpcError> {
        self.sup
            .reading_with(&self.store, &self.objects_dir, &mut self.reader, &self.req)
    }

    fn cache_counts(&self) -> (u64, u64, u64) {
        (
            self.sup.search_cache.raw_build_count(),
            self.sup.search_cache.secret_scan_count(),
            self.sup.search_cache.cache_hit_count(),
        )
    }

    fn reader_counts(&self) -> (usize, usize, usize) {
        (
            self.reader.changed_files_calls,
            self.reader.list_tree_calls,
            self.reader.tree_of_calls,
        )
    }

    fn cold_read(&self, from: usize) -> (Reading, usize, u64, Duration) {
        let (sup, mut reader, mut req) = Self::build_sup(
            self.sup.collective.data_dir(),
            self.store.repo_root(),
            &self.objects_dir,
            self.files,
            self.lines,
            self.max_tokens,
        );
        req.from = from;
        let t0 = Instant::now();
        let reading = sup
            .reading_with(&self.store, &self.objects_dir, &mut reader, &req)
            .expect("cold reading");
        let elapsed = t0.elapsed();
        (
            reading,
            reader.total_ops(),
            sup.search_cache.raw_build_count(),
            elapsed,
        )
    }
}

#[test]
fn search_plan_then_search_builds_pieces_and_scans_once() {
    let mut fx = TestFx::new(4, 2, 20_000);
    let plan = fx.read().expect("plan reading");
    assert_eq!(fx.cache_counts(), (1, 1, 0));
    assert_eq!(fx.reader_counts(), (1, 1, 2));

    let search = fx.read().expect("search reading");
    assert_eq!(fx.cache_counts(), (1, 1, 1));
    assert_eq!(fx.reader_counts(), (1, 1, 2));
    assert_eq!(
        (plan.pieces, plan.tokens, plan.total, plan.secret),
        (search.pieces, search.tokens, search.total, search.secret)
    );
}

#[test]
fn multipage_pagination_reuses_cached_pieces_with_zero_extra_git_or_pieces_work() {
    let mut fx = TestFx::new(12, 8, 250);
    let mut pages = 0_u64;
    loop {
        let plan = fx.read().expect("plan page");
        let search = fx.read().expect("search page");
        let (cold, _, _, _) = fx.cold_read(fx.req.from);
        assert_eq!(
            (&plan.pieces, plan.tokens, plan.total, plan.secret),
            (&search.pieces, search.tokens, search.total, search.secret)
        );
        assert_eq!(
            (&search.pieces, search.tokens, search.total, search.secret),
            (&cold.pieces, cold.tokens, cold.total, cold.secret)
        );
        pages += 1;
        fx.req.from += search.pieces.len();
        if fx.req.from >= search.total {
            break;
        }
    }

    assert!(pages >= 3, "expected multi-page review, got {pages} pages");
    assert_eq!(fx.cache_counts(), (1, 1, pages * 2 - 1));
    assert_eq!(fx.reader_counts(), (1, 1, 2));
}

#[test]
fn modifying_env_or_envrc_between_calls_invalidates_scan_and_blocks_new_secret() {
    let mut fx = TestFx::new(4, 2, 20_000);
    let initial = fx.read().expect("initial reading");
    assert_eq!((initial.secret, initial.total), (0, 4));
    assert_eq!(fx.cache_counts(), (1, 1, 0));

    let env_path = fx.store.repo_root().join(".env");
    fs::write(&env_path, "SERVICE_TOKEN=alpha_secret_token_value\n").expect("write .env");
    let after_env = fx.read().expect("reading after .env");
    assert_eq!(fx.cache_counts(), (1, 2, 0));
    assert_eq!((after_env.secret, after_env.total), (1, 3));
    assert!(
        after_env
            .pieces
            .iter()
            .all(|p| !p.text.contains("alpha_secret_token_value"))
    );

    let envrc_path = fx.store.repo_root().join(".envrc");
    fs::write(
        &envrc_path,
        "export OTHER_TOKEN=\"beta_envrc_secret_value\"\n",
    )
    .expect("write .envrc");
    let after_envrc = fx.read().expect("reading after .envrc");
    assert_eq!(fx.cache_counts(), (1, 3, 0));
    assert_eq!((after_envrc.secret, after_envrc.total), (2, 2));
    assert!(
        after_envrc
            .pieces
            .iter()
            .all(|p| !p.text.contains("beta_envrc_secret_value"))
    );

    // Fail closed when `.env` becomes a symlink.
    fs::remove_file(&env_path).expect("remove .env");
    symlink("/etc/hosts", &env_path).expect("symlink .env");
    let err = fx.read().err().expect("symlinked .env must fail closed");
    assert_eq!(err.0, REVIEW_ERROR);
    assert_eq!(fx.sup.search_cache.raw_build_count(), 1);
}

#[test]
fn indexes_and_graphs_reuse_committed_links_cache() {
    let mut fx = TestFx::new(4, 2, 20_000);
    let trees = [oid(11), oid(12)];
    let first_links = fx
        .sup
        .indexes(&fx.objects_dir, &mut fx.reader, trees)
        .expect("links 1");
    let second_links = fx
        .sup
        .indexes(&fx.objects_dir, &mut fx.reader, trees)
        .expect("links 2");
    assert!(Arc::ptr_eq(&first_links[0], &second_links[0]));
    assert!(Arc::ptr_eq(&first_links[1], &second_links[1]));

    let first_graphs = fx
        .sup
        .graphs(&fx.objects_dir, &mut fx.reader, trees)
        .expect("graphs 1");
    let second_graphs = fx
        .sup
        .graphs(&fx.objects_dir, &mut fx.reader, trees)
        .expect("graphs 2");
    assert!(Arc::ptr_eq(&first_graphs[0], &second_graphs[0]));
    assert!(Arc::ptr_eq(&first_graphs[1], &second_graphs[1]));
    assert_eq!(
        (fx.reader.list_tree_calls, fx.reader.read_blob_calls),
        (0, 0)
    );
}

#[test]
fn benchmark_cold_vs_warm_multipage_search() {
    const FILES: usize = 40;
    const LINES: usize = 10;
    const MAX_TOKENS: usize = 800;

    let mut fx = TestFx::new(FILES, LINES, MAX_TOKENS);
    // Warm one-time static regex/scanner initialization outside measurement.
    let _ = fx.cold_read(0);
    let mut offsets = Vec::new();
    let warm_start = Instant::now();
    let mut pages = 0_u64;
    let mut warm_hits_elapsed = Duration::ZERO;
    loop {
        offsets.push(fx.req.from);
        let t_plan = Instant::now();
        let plan = fx.read().expect("warm plan");
        if pages > 0 {
            warm_hits_elapsed += t_plan.elapsed();
        }
        let t_search = Instant::now();
        let search = fx.read().expect("warm search");
        warm_hits_elapsed += t_search.elapsed();
        assert_eq!(plan.pieces.len(), search.pieces.len());
        pages += 1;
        fx.req.from += search.pieces.len();
        if fx.req.from >= search.total {
            break;
        }
    }
    let warm_total = warm_start.elapsed();

    let (mut cold_ops, mut cold_raw_builds, mut cold_total) = (0, 0_u64, Duration::ZERO);
    for &from in &offsets {
        for _ in 0..2 {
            let (_, ops, builds, elapsed) = fx.cold_read(from);
            cold_ops += ops;
            cold_raw_builds += builds;
            cold_total += elapsed;
        }
    }

    assert!(pages >= 4, "expected >= 4 pages, got {pages}");
    assert_eq!(fx.sup.search_cache.raw_build_count(), 1);
    assert_eq!(cold_raw_builds, pages * 2);
    assert!(fx.reader.total_ops() < cold_ops);
    eprintln!(
        "multipage search benchmark ({FILES} files, {pages} pages, {} RPCs): \
         cold_total={cold_total:?} (raw_builds={cold_raw_builds}, reader_ops={cold_ops}) vs \
         warm_total={warm_total:?} (warm_hits={warm_hits_elapsed:?}, raw_builds={}, \
         secret_scans={}, cache_hits={}, reader_ops={})",
        pages * 2,
        fx.sup.search_cache.raw_build_count(),
        fx.sup.search_cache.secret_scan_count(),
        fx.sup.search_cache.cache_hit_count(),
        fx.reader.total_ops(),
    );
}
