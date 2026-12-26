//! The listing and the search over a real repository, with git run on the
//! host in place of Zone C.

use std::fs;
use std::path::Path;
use std::process::Command;

use collective::compact::ELLIPSIS;
use serde_json::json;

use super::*;
use crate::agent_shell_git::GIT_ENV;

/// Runs the tools' git commands in the worktree, with Zone C's environment.
#[derive(Debug)]
struct HostGit(PathBuf);

impl CommandConsole for HostGit {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .envs(GIT_ENV.iter().copied())
            .output()
            .map_err(|e| e.to_string())?;
        Ok(ConsoleRun {
            exit_code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            timed_out: false,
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
        FileSearch::new(Box::new(HostGit(root.clone())), root)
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
