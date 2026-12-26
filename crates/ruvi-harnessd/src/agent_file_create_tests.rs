//! New files over a real directory, with a writer that stands in for
//! Zone C, in a real repository.

use std::path::PathBuf;

use collective::surgical::text_hash;
use serde_json::json;

use super::*;
use crate::agent_surgical::FileReader;

#[derive(Debug)]
struct DirReader(PathBuf);

impl FileReader for DirReader {
    fn read(&self, path: &str, _limit: u32) -> Result<Vec<u8>, String> {
        std::fs::read(self.0.join(path)).map_err(|e| e.to_string())
    }
}

/// Creates in the directory; `garble` writes other bytes, as a file that
/// changed during the write would read back.
#[derive(Debug)]
struct DirCreator {
    root: PathBuf,
    garble: bool,
}

impl FileCreator for DirCreator {
    fn create(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let path = self.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = if self.garble { b"other" } else { bytes };
        std::fs::write(path, bytes).map_err(|e| e.to_string())
    }
}

struct Fixture {
    tmp: tempfile::TempDir,
    mode: Arc<TurnMode>,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("wt");
        std::fs::create_dir_all(root.join("src")).unwrap();
        Git::in_dir(&root).run(&["init", "--quiet"]).unwrap();
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(root.join(".git/info/exclude"), "/private.txt\n").unwrap();
        std::fs::write(tmp.path().join("wt/src/lib.rs"), "mine\n").unwrap();
        let mode = Arc::new(TurnMode::default());
        mode.set(ExecutionMode::Build);
        Self { tmp, mode }
    }

    fn root(&self) -> PathBuf {
        self.tmp.path().join("wt")
    }

    fn files(&self, garble: bool) -> FileCreates {
        let root = self.root();
        let reads = SurgicalReads::new(Box::new(DirReader(root.clone())), root.clone(), None);
        FileCreates::new(
            Arc::new(reads),
            Box::new(DirCreator {
                root: root.clone(),
                garble,
            }),
            Git::in_dir(&root),
            Arc::clone(&self.mode),
        )
    }

    fn create(&self, path: &str, text: &str) -> Result<String, String> {
        self.files(false)
            .create_file(&json!({ "path": path, "text": text }))
    }
}

/// A new file holds exactly the text, and the answer's lines and hash let
/// `edit_slice` go on without a read.
#[test]
fn a_new_file_is_created_with_its_directories() {
    let fx = Fixture::new();
    let text = "pub fn new() {}\n\n// end\n";
    assert_eq!(
        fx.create("src/deep/new.rs", text).unwrap(),
        format!("CREATED src/deep/new.rs L1-3 {}", text_hash(text).as_str())
    );
    assert_eq!(
        std::fs::read_to_string(fx.root().join("src/deep/new.rs")).unwrap(),
        text
    );
}

#[test]
fn an_empty_file_has_no_lines() {
    let fx = Fixture::new();
    assert_eq!(
        fx.create("src/empty", "").unwrap(),
        "CREATED src/empty: it is empty"
    );
}

/// Nothing that exists is written over: not a file, a directory, or what a
/// link leads to.
#[test]
fn what_exists_is_never_overwritten() {
    let fx = Fixture::new();
    #[cfg(unix)]
    std::os::unix::fs::symlink("src/lib.rs", fx.root().join("link.rs")).unwrap();
    for path in ["src/lib.rs", "src", "src/../src/lib.rs", "link.rs"] {
        if cfg!(unix) || path != "link.rs" {
            let err = fx.create(path, "taken\n").unwrap_err();
            assert!(err.contains("already exists"), "{path}: {err}");
        }
    }
    let lib = std::fs::read_to_string(fx.root().join("src/lib.rs")).unwrap();
    assert_eq!(lib, "mine\n");
}

#[test]
fn paths_outside_the_worktree_and_in_git_are_refused() {
    let fx = Fixture::new();
    #[cfg(unix)]
    std::os::unix::fs::symlink(fx.tmp.path(), fx.root().join("out")).unwrap();
    for path in [
        "",
        "../new.rs",
        "/tmp/new.rs",
        ".git/hooks/x",
        "a/.git/config",
        "out/new.rs",
    ] {
        if cfg!(unix) || path != "out/new.rs" {
            assert!(fx.create(path, "x\n").is_err(), "{path}");
        }
    }
    assert!(!fx.tmp.path().join("new.rs").exists());
}

/// Plan mode neither offers nor runs the tool.
#[test]
fn plan_mode_creates_nothing() {
    let fx = Fixture::new();
    assert!(fx.files(false).is_offered());
    fx.mode.set(ExecutionMode::Plan);
    assert!(!fx.files(false).is_offered());
    assert!(fx.create("new.rs", "x\n").unwrap_err().contains("Plan"));
    assert!(!fx.root().join("new.rs").exists());
}

/// What the review would not show is not created: a file git ignores, by the
/// project's rules or by the ones the user keeps out of the repository, one
/// git would call binary, and a name or a size that can't be shown.
#[test]
fn what_the_review_would_not_show_is_refused() {
    let fx = Fixture::new();
    for path in ["new.log", "src/new.log", "private.txt"] {
        let err = fx.create(path, "x\n").unwrap_err();
        assert!(err.contains("review"), "{path}: {err}");
    }
    assert!(fx.create("new.rs", "a\0b").is_err());
    assert!(fx.create("a\nb.rs", "x\n").is_err());
    assert!(fx.create("a\u{202e}b.rs", "x\n").is_err());
    let large = "x".repeat(usize::try_from(MAX_READ_BYTES).unwrap() + 1);
    assert!(fx.create("new.rs", &large).is_err());
    assert_eq!(std::fs::read_dir(fx.root()).unwrap().count(), 3);
}

/// When git cannot say whether it ignores a path, nothing is created.
#[test]
fn a_path_git_cannot_judge_is_refused() {
    let fx = Fixture::new();
    std::fs::remove_dir_all(fx.root().join(".git")).unwrap();
    std::fs::write(fx.root().join(".git"), "not a repository").unwrap();
    assert!(fx.create("new.rs", "x\n").is_err());
    assert!(!fx.root().join("new.rs").exists());
}

/// A file that does not read back as the given text is reported.
#[test]
fn a_file_that_does_not_read_back_is_reported() {
    let fx = Fixture::new();
    let err = fx
        .files(true)
        .create_file(&json!({ "path": "new.rs", "text": "x\n" }))
        .unwrap_err();
    assert!(err.contains("read it"), "{err}");
}
