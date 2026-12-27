//! Git processes that still run. A lock file doesn't say who made it, so it
//! only counts as left behind when no git works where it is.

use std::path::Path;

/// Whether a git that this process didn't start works in one of `places`, as
/// far as this process can see: a sandbox hides those outside it.
#[cfg(target_os = "linux")]
pub(super) fn git_works_in(places: &[&Path]) -> bool {
    let places: Vec<_> = places
        .iter()
        .filter_map(|place| place.canonicalize().ok())
        .collect();
    let Ok(processes) = std::fs::read_dir(linux::PROCESSES) else {
        return false;
    };
    processes
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .any(|id| {
            linux::is_git(id)
                && linux::directory_of(id)
                    .is_some_and(|dir| places.iter().any(|place| dir.starts_with(place)))
                && !linux::is_ours(id)
        })
}

/// This system has no list of processes to look at.
#[cfg(not(target_os = "linux"))]
pub(super) fn git_works_in(_places: &[&Path]) -> bool {
    false
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::{Path, PathBuf};

    /// Where Linux lists the processes, each in a directory named by its number.
    pub(super) const PROCESSES: &str = "/proc";
    /// How the name of git, and of the programs it consists of, starts.
    const GIT: &str = "git";
    /// The line of a process's status that has the number of its parent.
    const PARENT: &str = "PPid:";

    fn file(id: u32, name: &str) -> PathBuf {
        Path::new(PROCESSES).join(id.to_string()).join(name)
    }

    pub(super) fn is_git(id: u32) -> bool {
        std::fs::read(file(id, "comm")).is_ok_and(|name| name.starts_with(GIT.as_bytes()))
    }

    pub(super) fn directory_of(id: u32) -> Option<PathBuf> {
        std::fs::read_link(file(id, "cwd")).ok()
    }

    /// Whether this process started `id`, or started who did.
    pub(super) fn is_ours(mut id: u32) -> bool {
        while id != std::process::id() {
            let status = std::fs::read(file(id, "status")).unwrap_or_default();
            let parent = String::from_utf8_lossy(&status)
                .lines()
                .find_map(|line| line.strip_prefix(PARENT)?.trim().parse().ok());
            match parent {
                Some(parent) if parent != 0 => id = parent,
                _ => return false,
            }
        }
        true
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "live_tests.rs"]
mod tests;
