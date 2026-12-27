//! The daemon starts programs in one place, which confines them: only the
//! files listed here can start one themselves, and each says why it may.

use std::fs;
use std::path::{Path, PathBuf};

/// Files that can start a program. The daemon's run one of the computer's,
/// outside a sandbox.
const CAN_START_ONE: [&str; 12] = [
    // What makes the sandboxes, and the trampoline inside them.
    "ruvi-harness-sandbox/src/bubblewrap.rs",
    "ruvi-harness-sandbox/src/exec_relay.rs",
    "ruvi-harness-sandbox/src/landlock.rs",
    "ruvi-harness-sandbox/src/policy.rs",
    "ruvi-harness-sandbox/src/running.rs",
    "ruvi-harness-sandbox/src/spawner.rs",
    // `date`: which day it is for the user.
    "ruvi-harnessd/src/day_spend.rs",
    // The daemon's own Git, on a repository that the user approved.
    "ruvi-harnessd/src/git.rs",
    // Asks Git where its helpers are, outside any repository.
    "ruvi-harnessd/src/shim.rs",
    // `date`: an hour as the user reads it.
    "ruvi-harnessd/src/supervisor_plan.rs",
    // `kill -0`, off Linux: whether a process still runs.
    "ruvi-harnessd/src/worktrees/locks.rs",
    // Asks Git for the user's own ignore file, from the user's config.
    "ruvi-harnessd/src/worktrees/photo.rs",
];
const CRATES: [&str; 2] = ["ruvi-harness-sandbox", "ruvi-harnessd"];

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

/// `text` without its comments, and without what only tests have: an item
/// after `#[cfg(test)]` ends in its first line, or at the brace that is as far
/// to the right as its attribute.
fn code(text: &str) -> String {
    let mut kept = String::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let start = line.trim_start();
        if start.starts_with("#[cfg(test)]") || start.starts_with("#[cfg(all(test") {
            let end = format!("{}}}", &line[..line.len() - start.len()]);
            let mut item = lines.by_ref().skip_while(|line| line.contains("#["));
            if item.next().is_some_and(|first| first.ends_with('{')) {
                lines.by_ref().find(|line| *line == end);
            }
        } else if !start.starts_with("//") {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}

/// Whether `code` names the standard library's way to start a program, under
/// any name it then gives it.
fn can_start_one(code: &str) -> bool {
    code.split("process::").skip(1).any(|after| {
        let named = match after.strip_prefix('{') {
            Some(list) => list.split('}').next().unwrap_or_default(),
            None => after.split(|c: char| !c.is_alphanumeric()).next().unwrap(),
        };
        named
            .split(|c: char| !c.is_alphanumeric())
            .any(|name| name == "Command")
            || after.starts_with('*')
    })
}

#[test]
fn only_the_listed_files_can_start_a_program() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for name in CRATES {
        sources(&crates.join(name).join("src"), &mut files);
    }
    let mut found: Vec<String> = files
        .iter()
        .filter(|file| can_start_one(&code(&fs::read_to_string(file).unwrap())))
        .map(|file| file.strip_prefix(crates).unwrap().display().to_string())
        .collect();
    found.sort();
    assert_eq!(found, CAN_START_ONE, "use `Sandboxes` to start a program");
}

#[test]
fn a_new_name_and_code_after_the_tests_are_seen() {
    let start = |line: &str| can_start_one(&code(line));
    assert!(start("use std::process::Command as Program;"));
    assert!(start("use std::process::{Child, Command};"));
    assert!(start("    std::process::Command::new(name)"));
    assert!(!start("use std::process::{ExitStatus, exit};"));
    assert!(!start("// std::process::Command"));
    let tests = "#[cfg(test)]\nmod tests {\n    use std::process::Command;\n}\n";
    assert!(!start(tests));
    let after = "use std::process::Command;\n";
    assert!(start(&format!("{tests}{after}")));
    assert!(start(&format!("#[cfg(test)]\nmod error_tests;\n{after}")));
}
