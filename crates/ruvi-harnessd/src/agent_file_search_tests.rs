//! The listing and the search over a real repository, with git run on the
//! host in place of Zone C.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use collective::compact::ELLIPSIS;
use serde_json::json;

use super::*;
use crate::agent_shell_git::GIT_ENV;

/// Runs the tools' git commands in the worktree, with Zone C's environment.
#[derive(Debug)]
struct HostGit {
    root: PathBuf,
    calls: Arc<AtomicUsize>,
}

impl HostGit {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl CommandConsole for HostGit {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .envs(GIT_ENV.iter().copied())
            .output()
            .map_err(|e| e.to_string())?;
        Ok(ConsoleRun {
            exit_code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            timed_out: false,
            ..ConsoleRun::default()
        })
    }
}

/// Runs `sh` in the worktree with Zone C's git environment and a private `TMPDIR`.
#[derive(Debug)]
struct HostSh {
    root: PathBuf,
    calls: Arc<AtomicUsize>,
}

impl HostSh {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl CommandConsole for HostSh {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let out = Command::new("sh")
            .args(args)
            .current_dir(&self.root)
            .env("TMPDIR", tmp.path())
            .envs(GIT_ENV.iter().copied())
            .output()
            .map_err(|e| e.to_string())?;
        Ok(ConsoleRun {
            exit_code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            timed_out: false,
            ..ConsoleRun::default()
        })
    }
}

/// Answers every command with one fixed run.
#[derive(Debug)]
struct Fixed(ConsoleRun);

impl CommandConsole for Fixed {
    fn run(&self, _args: &[String]) -> Result<ConsoleRun, String> {
        Ok(self.0.clone())
    }
}

struct Fixture {
    tmp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let fx = Self { tmp };
        fx.git(&["init", "-q"]);
        fx.write(".gitignore", "*.log\ntarget/\n");
        fx.write("src/lib.rs", "fn one() {}\n    let needle = a.b;\n");
        fx.write("src/old.rs", "needle\n");
        fx.write("src/kept.log", "needle\n");
        fx.git(&["add", "-f", "."]);
        fs::remove_file(fx.root().join("src/old.rs")).unwrap();
        fx.write("src/new.rs", "// needle axb\n");
        fx.write("target/out.txt", "needle\n");
        fx.write("odd :(x) [y].md", "needle\n");
        fx
    }

    fn root(&self) -> &Path {
        self.tmp.path()
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(self.root())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn search(&self) -> FileSearch {
        let root = self.root().canonicalize().unwrap();
        FileSearch::new(Box::new(HostGit::new(root.clone())), root)
    }

    fn search_sh(&self) -> (FileSearch, Arc<AtomicUsize>) {
        let root = self.root().canonicalize().unwrap();
        let sh = HostSh::new(root.clone());
        let calls = Arc::clone(&sh.calls);
        let fs = FileSearch::new(Box::new(HostGit::new(root.clone())), root)
            .with_search_runner(Box::new(sh));
        (fs, calls)
    }
}

/// The list is the worktree as it is now: new files are in it, deleted ones
/// are not, and ignored ones only when git tracks them.
#[test]
fn the_list_holds_the_files_of_the_worktree_now() {
    let fx = Fixture::new();
    assert_eq!(
        fx.search().list_files(&json!({})).unwrap(),
        "files: 5\n.gitignore\nodd :(x) [y].md\nsrc/kept.log\nsrc/lib.rs\nsrc/new.rs"
    );
}

/// `path` keeps one directory or one file, and is never read as a pattern.
#[test]
fn a_path_narrows_the_list() {
    let fx = Fixture::new();
    let list = |path: &str| fx.search().list_files(&json!({ "path": path })).unwrap();
    assert_eq!(
        list("src"),
        "files: 3\nsrc/kept.log\nsrc/lib.rs\nsrc/new.rs"
    );
    assert_eq!(list("odd :(x) [y].md"), "files: 1\nodd :(x) [y].md");
    assert_eq!(list("sr*"), "files: 0");
}

/// The sandbox's own mount points are not the agent's files.
#[test]
fn mount_points_are_not_listed() {
    let fx = Fixture::new();
    fx.write(".mcp.json", "");
    let path = fx.root().join(".mcp.json");
    let mut mode = fs::metadata(&path).unwrap().permissions();
    mode.set_readonly(true);
    fs::set_permissions(&path, mode).unwrap();
    let text = fx.search().list_files(&json!({})).unwrap();
    assert!(text.starts_with("files: 5\n"), "{text}");
    assert!(!text.contains(".mcp.json"), "{text}");
}

/// A mount point made for this one command is gone when it ends.
#[test]
fn mount_points_that_are_gone_are_not_listed() {
    let tmp = tempfile::tempdir().unwrap();
    let run = ConsoleRun {
        exit_code: Some(0),
        stdout: "? .mcp.json\0? a\0H .envrc\0".to_owned(),
        ..ConsoleRun::default()
    };
    let search = FileSearch::new(Box::new(Fixed(run)), tmp.path().to_path_buf());
    let text = search.list_files(&json!({})).unwrap();
    assert_eq!(text, "files: 2\n.envrc\na");
}

/// A name that could pass for two lines is counted, not shown.
#[cfg(unix)]
#[test]
fn names_that_cannot_be_shown_are_counted() {
    let fx = Fixture::new();
    fx.write("src/a\nsrc/forged.rs", "");
    let text = fx.search().list_files(&json!({ "path": "src" })).unwrap();
    assert!(!text.contains("forged"), "{text}");
    assert!(text.starts_with("files: 3\n"), "{text}");
    assert!(text.ends_with("\nleft out, because their names cannot be shown: 1"));
}

/// Text is found literally in tracked and new files, with its line; deleted
/// and ignored files are not searched, unless git tracks them.
#[test]
fn literal_text_is_found_with_its_line() {
    let fx = Fixture::new();
    assert_eq!(
        fx.search()
            .search_text(&json!({ "text": "needle" }))
            .unwrap(),
        "matching lines: 4\nodd :(x) [y].md:1:needle\nsrc/kept.log:1:needle\n\
         src/lib.rs:2:    let needle = a.b;\nsrc/new.rs:1:// needle axb"
    );
    assert_eq!(
        fx.search().search_text(&json!({ "text": "a.b" })).unwrap(),
        "matching lines: 1\nsrc/lib.rs:2:    let needle = a.b;"
    );
}

/// `regex` reads the text as an extended regular expression, and one git
/// cannot read is refused with a line that says so.
#[test]
fn a_regular_expression_is_searched_when_asked() {
    let fx = Fixture::new();
    let find = |text: &str| {
        fx.search()
            .search_text(&json!({ "text": text, "regex": true, "path": "src" }))
    };
    assert_eq!(
        find("a.b").unwrap(),
        "matching lines: 2\nsrc/lib.rs:2:    let needle = a.b;\nsrc/new.rs:1:// needle axb"
    );
    assert!(find("(").unwrap_err().contains("regular expression"));
}

/// Text that looks like an option is still only text.
#[test]
fn text_is_never_an_option() {
    let fx = Fixture::new();
    fx.write("src/args.rs", "--open-files-in-pager=x\n");
    assert_eq!(
        fx.search()
            .search_text(&json!({ "text": "--open-files-in-pager=x" }))
            .unwrap(),
        "matching lines: 1\nsrc/args.rs:1:--open-files-in-pager=x"
    );
}

/// Nothing found is an answer, not an error.
#[test]
fn nothing_found_is_said() {
    let fx = Fixture::new();
    assert_eq!(
        fx.search()
            .search_text(&json!({ "text": "absent" }))
            .unwrap(),
        "matching lines: 0"
    );
}

/// A long line is cut, so one minified file cannot fill the answer.
#[test]
fn long_lines_are_cut() {
    let fx = Fixture::new();
    fx.write("src/min.js", &format!("unique{}\n", "x".repeat(5000)));
    let text = fx
        .search()
        .search_text(&json!({ "text": "unique" }))
        .unwrap();
    assert!(text.len() < 1000, "{}", text.len());
    assert!(text.ends_with(ELLIPSIS), "{text}");
}

/// A link is not followed: what it points at may be outside the worktree.
#[cfg(unix)]
#[test]
fn links_are_not_searched_through() {
    let fx = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), "outside text\n").unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret"), fx.root().join("new")).unwrap();
    std::os::unix::fs::symlink(outside.path(), fx.root().join("dir")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret"), fx.root().join("held")).unwrap();
    fx.git(&["add", "held"]);
    assert_eq!(
        fx.search()
            .search_text(&json!({ "text": "outside text" }))
            .unwrap(),
        "matching lines: 0"
    );
}

/// Bad arguments are refused before git runs.
#[test]
fn bad_arguments_are_refused() {
    let search = Fixture::new().search();
    for path in ["../x", "/etc", ".git", "src/../../x"] {
        assert!(
            search.list_files(&json!({ "path": path })).is_err(),
            "{path}"
        );
        assert!(
            search
                .search_text(&json!({ "text": "x", "path": path }))
                .is_err(),
            "{path}"
        );
    }
    for text in ["", "a\nb", "a\0b"] {
        assert!(search.search_text(&json!({ "text": text })).is_err());
    }
    assert!(search.search_text(&json!({})).is_err());
    assert!(
        search
            .search_text(&json!({ "text": "x", "regex": "yes" }))
            .is_err()
    );
}

/// An answer cut short, by the time limit or by its size, never passes for
/// a whole one.
#[test]
fn a_cut_run_is_never_a_whole_answer() {
    let timed_out = ConsoleRun {
        timed_out: true,
        ..ConsoleRun::default()
    };
    let search = FileSearch::new(Box::new(Fixed(timed_out)), "/w".into());
    assert!(search.list_files(&json!({})).unwrap_err().contains("path"));
    let full = ConsoleRun {
        exit_code: Some(0),
        stdout: "? a\0".repeat(MAX_ZONE_C_OUTPUT_BYTES / 4),
        ..ConsoleRun::default()
    };
    let search = FileSearch::new(Box::new(Fixed(full)), "/w".into());
    assert!(search.list_files(&json!({})).unwrap_err().contains("path"));
}

/// Tracked ignored files with special pathspec characters, deleted tracked
/// ignored files, and tracked ignored symlinks are handled cleanly in both
/// the console fallback and the single-sandbox `sh` runner.
#[test]
fn tracked_ignored_special_names_deleted_and_symlinks() {
    let fx = Fixture::new();
    fx.write("odd :(x) [y].log", "special needle\n");
    fx.write("deleted.log", "special needle\n");
    fx.git(&["add", "-f", "--", "odd :(x) [y].log", "deleted.log"]);
    fs::remove_file(fx.root().join("deleted.log")).unwrap();

    #[cfg(unix)]
    let _outside = {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), "outside special needle\n").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), fx.root().join("link.log"))
            .unwrap();
        std::os::unix::fs::symlink("/nonexistent/target", fx.root().join("broken.log")).unwrap();
        fx.git(&["add", "-f", "--", "link.log", "broken.log"]);
        outside
    };

    let (sh_search, sh_calls) = fx.search_sh();
    for search in [&fx.search(), &sh_search] {
        assert_eq!(
            search
                .search_text(&json!({ "text": "special needle" }))
                .unwrap(),
            "matching lines: 1\nodd :(x) [y].log:1:special needle"
        );
        assert_eq!(
            search
                .search_text(&json!({ "text": "special needle", "path": "odd :(x) [y].log" }))
                .unwrap(),
            "matching lines: 1\nodd :(x) [y].log:1:special needle"
        );
        assert_eq!(
            search
                .search_text(&json!({ "text": "absent in ignored" }))
                .unwrap(),
            "matching lines: 0"
        );
    }
    assert_eq!(sh_calls.load(Ordering::Relaxed), 3);
}

/// A repository with no tracked ignored files skips the second `git grep`
/// pass in both the console fallback and the single-sandbox `sh` runner.
#[test]
fn empty_tracked_ignored_repo_skips_second_grep() {
    let tmp = tempfile::tempdir().unwrap();
    let fx = Fixture { tmp };
    fx.git(&["init", "-q"]);
    fx.write(".gitignore", "*.log\n");
    fx.write("src/lib.rs", "fn hit() {}\n");
    fx.git(&["add", "."]);
    fx.write("src/new.rs", "// hit\n");
    fx.write("ignored.log", "hit\n");

    let root = fx.root().canonicalize().unwrap();
    let git = HostGit::new(root.clone());
    let git_calls = Arc::clone(&git.calls);
    let console = FileSearch::new(Box::new(git), root);
    let (sh_search, sh_calls) = fx.search_sh();

    let expected = "matching lines: 2\nsrc/lib.rs:1:fn hit() {}\nsrc/new.rs:1:// hit";
    assert_eq!(
        console.search_text(&json!({ "text": "hit" })).unwrap(),
        expected
    );
    // Primary `git grep --untracked` + `git ls-files`, no second `git grep`.
    assert_eq!(git_calls.load(Ordering::Relaxed), 2);

    assert_eq!(
        sh_search.search_text(&json!({ "text": "hit" })).unwrap(),
        expected
    );
    assert_eq!(sh_calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        sh_search.search_text(&json!({ "text": "absent" })).unwrap(),
        "matching lines: 0"
    );
    assert_eq!(sh_calls.load(Ordering::Relaxed), 2);
}

/// The single-sandbox `sh` runner reports invalid regexes and `git ls-files`
/// failures as errors rather than empty results.
#[test]
fn sh_runner_reports_regex_and_ls_files_errors() {
    let fx = Fixture::new();
    let (sh_search, _) = fx.search_sh();
    assert!(
        sh_search
            .search_text(&json!({ "text": "(", "regex": true }))
            .unwrap_err()
            .contains("regular expression")
    );

    let not_a_repo = tempfile::tempdir().unwrap();
    let root = not_a_repo.path().canonicalize().unwrap();
    let sh = FileSearch::new(Box::new(HostGit::new(root.clone())), root.clone())
        .with_search_runner(Box::new(HostSh::new(root)));
    assert!(sh.search_text(&json!({ "text": "x" })).is_err());
}
