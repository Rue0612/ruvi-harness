//! What an agent may write in its private home.

use std::path::Path;

/// Directory the test config lists in `home_writable`.
pub const WRITABLE_DIR: &str = ".fake/sessions";
/// Paths in the home, and whether the agent may create them.
const WRITES: &[(&str, bool)] = &[
    (".fake/sessions/s-1.jsonl", true),
    (".fake/settings.json", false),
    (".fake/hooks/run.sh", false),
    (".config.json", false),
];

/// Tries each write, then to move the configuration out of the way; answers
/// `ok` or what went wrong. Runs in the agent.
pub fn probe(home: &Path) -> String {
    for &(path, expected) in WRITES {
        let file = home.join(path);
        let made = file.parent().map(std::fs::create_dir_all);
        let written = made.is_some_and(|made| made.is_ok()) && std::fs::write(&file, "x").is_ok();
        if written != expected {
            return format!("{path}:{written}");
        }
    }
    for moved in [home.to_path_buf(), home.join(".fake")] {
        if std::fs::rename(&moved, moved.with_extension("old")).is_ok() {
            return format!("moved:{}", moved.display());
        }
    }
    "ok".to_owned()
}
