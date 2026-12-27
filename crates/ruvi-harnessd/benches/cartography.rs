//! Cartography performance against `docs/cartography-design.md` §6.
//!
//! Indexes a real repository end to end (confined git reader, confined
//! parser helper, per-blob cache, symbol graph) and prints each measure next
//! to its target; it exits with an error when one is missed. Linux only, like
//! the sandbox.
//!
//! ```text
//! cargo build --release -p ruvi-harness-indexer
//! cargo bench -p ruvi-harnessd --bench cartography [-- <repository>]
//! ```
//!
//! The repository defaults to this workspace; it must be a git checkout,
//! and its `HEAD` commit is indexed. Git must meet the reader's version
//! floor. Queries are measured on one thread: the 100-agent load of the
//! target is not simulated here.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("cartography bench: Linux only");
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    linux::run()
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode};
    use std::time::{Duration, Instant};

    use collective::cartography::blast::DEFAULT_BLAST_DEPTH;
    use collective::cartography::graph::{NodeId, SymbolGraph};
    use ruvi_harness_sandbox::{Sandbox, Sandboxes};
    use ruvi_harnessd::cartography::{
        DEFAULT_BLOB_TIMEOUT, DEFAULT_CACHE_BYTES, Indexer, IndexerSandbox, RUST_SOURCE_SUFFIX,
        SharedBlobCache, find_indexer, index_blobs, index_tree,
    };
    use ruvi_harnessd::git_reader::{BlobRead, GitReader, GitReaderSpec, ObjectId};

    /// §6: p99 of one blast-radius query at the default depth.
    const QUERY_P99_TARGET: Duration = Duration::from_millis(5);
    /// §6: p99 of re-indexing one changed blob, spawn amortized.
    const INCREMENTAL_P99_TARGET: Duration = Duration::from_millis(10);
    /// §6: cold index of 100 kLOC.
    const COLD_PER_100_KLOC_TARGET: Duration = Duration::from_secs(1);
    /// Lines in the §6 reference size.
    const REFERENCE_LINES: u64 = 100_000;
    /// Percentile reported for latencies.
    const PERCENTILE: f64 = 0.99;
    /// Single-blob runs used to measure the helper's spawn cost.
    const SPAWN_SAMPLES: usize = 20;
    /// Graph builds timed (the graph is recomputed per tree, §5).
    const GRAPH_SAMPLES: usize = 5;
    /// Bytes in a mebibyte, for the memory line.
    const MEBIBYTE: f64 = 1024.0 * 1024.0;
    /// Microseconds in a millisecond, for printing.
    const MICROS_PER_MILLI: f64 = 1000.0;

    pub fn run() -> ExitCode {
        let repo = std::env::args()
            .nth(1)
            .filter(|arg| !arg.starts_with('-'))
            .map_or_else(workspace_root, PathBuf::from);
        let trampoline = PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd"));
        let Some(helper) = find_indexer(&trampoline) else {
            eprintln!("build the helper first: cargo build --release -p ruvi-harness-indexer");
            return ExitCode::FAILURE;
        };
        let sandboxes = Sandboxes::new(trampoline, std::env::var_os("PATH").as_deref());
        if !sandboxes.available() {
            eprintln!("bwrap not found in PATH: the helper runs inside it");
            return ExitCode::FAILURE;
        }
        let sandbox = IndexerSandbox { sandboxes, helper };
        let shims = tempfile::tempdir().expect("temp dir");
        let spec = GitReaderSpec::new(
            sandbox.sandboxes.own_program().to_path_buf(),
            shims.path().to_path_buf(),
            objects_dir(&repo),
        )
        .expect("git in PATH");
        let mut reader = GitReader::open(spec).expect("git reader (version floor?)");
        let commit = ObjectId::parse(&git(&repo, &["rev-parse", "HEAD"])).expect("HEAD id");
        let tree = reader.tree_of(commit).expect("tree");
        let launch = || sandbox.command();
        let blobs = rust_blobs(&mut reader, tree);
        let lines: u64 = blobs.iter().map(|blob| line_count(blob)).sum();
        println!(
            "repository: {} ({} Rust files, {lines} lines)",
            repo.display(),
            blobs.len()
        );

        let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
        let start = Instant::now();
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
        let cold = start.elapsed();
        let mut misses = report(
            "cold index per 100 kLOC",
            cold.mul_f64(ratio(REFERENCE_LINES, lines)),
            COLD_PER_100_KLOC_TARGET,
        );
        println!("  (measured {} for {lines} lines)", millis(cold));
        let cache_bytes = u64::try_from(cache.used_bytes()).unwrap_or(u64::MAX);
        println!(
            "cache memory per 100 kLOC: {:.1} MiB",
            ratio(cache_bytes, lines) * ratio(REFERENCE_LINES, 1) / MEBIBYTE
        );

        let graph_time = (0..GRAPH_SAMPLES)
            .map(|_| {
                let start = Instant::now();
                std::hint::black_box(index.graph());
                start.elapsed()
            })
            .min()
            .unwrap_or_default();
        let graph = index.graph();
        let coverage = graph.coverage();
        println!(
            "graph build: {} ({} edges; references {} resolved, {} ambiguous, {} unresolved)",
            millis(graph_time),
            graph.edges().len(),
            coverage.resolved,
            coverage.ambiguous,
            coverage.unresolved
        );
        misses += report("blast radius p99", query_p99(&graph), QUERY_P99_TARGET);
        misses += report(
            "incremental blob p99",
            incremental_p99(&launch, &blobs),
            INCREMENTAL_P99_TARGET,
        );
        if misses == 0 {
            ExitCode::SUCCESS
        } else {
            eprintln!("{misses} target(s) missed: reopen design §1 with these numbers");
            ExitCode::FAILURE
        }
    }

    /// The p99 of one blast-radius query per symbol.
    fn query_p99(graph: &SymbolGraph) -> Duration {
        let nodes: Vec<NodeId> = graph
            .files()
            .iter()
            .enumerate()
            .flat_map(|(file, entry)| {
                (0..entry.symbols.len()).map(move |symbol| NodeId {
                    file: u32::try_from(file).expect("file index"),
                    symbol: u32::try_from(symbol).expect("symbol index"),
                })
            })
            .collect();
        let samples = nodes
            .iter()
            .map(|node| {
                let start = Instant::now();
                std::hint::black_box(graph.blast_radius(&[*node], DEFAULT_BLAST_DEPTH));
                start.elapsed()
            })
            .collect();
        percentile(samples)
    }

    /// The p99 of one blob's parse and extract: each blob in a helper of its
    /// own, less the median cost of a helper over an empty blob.
    fn incremental_p99(launch: &dyn Fn() -> Sandbox, blobs: &[Vec<u8>]) -> Duration {
        let mut spawn: Vec<Duration> = (0..SPAWN_SAMPLES)
            .map(|_| time_batch(launch, &[b""]))
            .collect();
        spawn.sort_unstable();
        let spawn = spawn[spawn.len() / 2];
        println!("  (helper spawn median {})", millis(spawn));
        let samples: Vec<Duration> = blobs
            .iter()
            .map(|blob| time_batch(launch, &[blob.as_slice()]).saturating_sub(spawn))
            .collect();
        if let Some((time, blob)) = samples.iter().zip(blobs).max_by_key(|(time, _)| **time) {
            println!(
                "  (slowest blob {} for {} lines)",
                millis(*time),
                line_count(blob)
            );
        }
        percentile(samples)
    }

    fn time_batch(launch: &dyn Fn() -> Sandbox, blobs: &[&[u8]]) -> Duration {
        let start = Instant::now();
        index_blobs(launch, blobs, DEFAULT_BLOB_TIMEOUT).expect("helper");
        start.elapsed()
    }

    /// The bytes of every Rust blob of `tree`.
    fn rust_blobs(reader: &mut GitReader, tree: ObjectId) -> Vec<Vec<u8>> {
        let listing = reader.list_tree(tree).expect("listing");
        listing
            .files
            .iter()
            .filter(|file| file.path.ends_with(RUST_SOURCE_SUFFIX))
            .filter_map(|file| match reader.read_blob(file.blob).expect("blob") {
                BlobRead::Bytes(bytes) => Some(bytes),
                BlobRead::TooLarge { .. } => None,
            })
            .collect()
    }

    fn line_count(blob: &[u8]) -> u64 {
        let lines = blob.split(|byte| *byte == b'\n').count().saturating_sub(1);
        u64::try_from(lines).unwrap_or(u64::MAX)
    }

    fn percentile(mut samples: Vec<Duration>) -> Duration {
        samples.sort_unstable();
        let Some(last) = samples.len().checked_sub(1) else {
            return Duration::ZERO;
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "an index into a sample list, far below 2^52"
        )]
        let index = (last as f64 * PERCENTILE).ceil() as usize;
        samples[index.min(last)]
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "line and byte counts far below 2^52"
    )]
    fn ratio(numerator: u64, denominator: u64) -> f64 {
        numerator as f64 / denominator.max(1) as f64
    }

    fn report(name: &str, measured: Duration, target: Duration) -> usize {
        let verdict = if measured <= target { "ok" } else { "MISSED" };
        println!(
            "{name}: {} (target {}) {verdict}",
            millis(measured),
            millis(target)
        );
        usize::from(measured > target)
    }

    #[expect(clippy::cast_precision_loss, reason = "durations far below 2^52 us")]
    fn millis(duration: Duration) -> String {
        format!("{:.3} ms", duration.as_micros() as f64 / MICROS_PER_MILLI)
    }

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn objects_dir(repo: &Path) -> PathBuf {
        let common = git(
            repo,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        );
        PathBuf::from(common).join("objects")
    }

    /// Runs the host's git in the (trusted) benchmark repository.
    fn git(repo: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("git");
        assert!(output.status.success(), "git {args:?} failed");
        String::from_utf8(output.stdout)
            .expect("utf-8")
            .trim()
            .to_owned()
    }
}
