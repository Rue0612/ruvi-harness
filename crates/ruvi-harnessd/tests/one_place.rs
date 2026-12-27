//! The daemon starts programs in one place, which confines them: only the
//! files listed here start one themselves, and each says why it may.

use std::fs;
use std::path::{Path, PathBuf};

/// Files that start a program of the system outside a sandbox.
const STARTS_ONE: [&str; 6] = [
    // `date`: which day it is for the user.
    "day_spend.rs",
    // The daemon's own Git, on a repository that the user approved.
    "git.rs",
    // Asks Git where its helpers are, outside any repository.
    "shim.rs",
    // `date`: an hour as the user reads it.
    "supervisor_plan.rs",
    // `kill -0`, off Linux: whether a process still runs.
    "worktrees/locks.rs",
    // Asks Git for the user's own ignore file, from the user's config.
    "worktrees/photo.rs",
];
const STARTS: &str = "Command::new(";
/// Unit tests in the file of what they test come after this.
const TESTS: &str = "#[cfg(test)]\nmod ";

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|kind| kind == "rs") && !name.ends_with("tests.rs") {
            found.push(path);
        }
    }
}

#[test]
fn only_the_listed_files_start_a_program() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    let mut start_one: Vec<String> = files
        .iter()
        .filter(|file| {
            let text = fs::read_to_string(file).unwrap();
            let code = text.split(TESTS).next().unwrap_or_default();
            code.contains(STARTS)
        })
        .map(|file| file.strip_prefix(&src).unwrap().display().to_string())
        .collect();
    start_one.sort();
    assert_eq!(start_one, STARTS_ONE, "use `Sandboxes` to start a program");
}
