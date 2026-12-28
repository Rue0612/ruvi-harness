//! Git processes that still run. A lock file doesn't say who made it, so it
//! only counts as left behind when no git works where it is.

#[cfg(target_os = "linux")]
use std::io::ErrorKind;
use std::path::Path;

/// Whether a git that this process didn't start, and that can have made the file
/// of the user `owner`, works in one of `places`, as far as this process can
/// see: a sandbox hides those outside it.
#[cfg(target_os = "linux")]
pub(super) fn git_works_in(places: &[&Path], owner: u32) -> bool {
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
                && match linux::directory_of(id) {
                    Ok(dir) => places.iter().any(|place| dir.starts_with(place)),
                    // Another user's: it can be there.
                    Err(err) => {
                        err.kind() != ErrorKind::NotFound && linux::user_of(id) == Some(owner)
                    }
                }
                && !linux::is_ours(id)
        })
}

/// This system has no list of processes to look at.
#[cfg(not(target_os = "linux"))]
pub(super) fn git_works_in(_places: &[&Path], _owner: u32) -> bool {
    false
}

#[cfg(target_os = "linux")]
mod linux {
    use std::os::unix::fs::MetadataExt as _;
    use std::path::{Path, PathBuf};

    /// Where Linux lists the processes, each in a directory named by its number.
    pub(super) const PROCESSES: &str = "/proc";
    /// The name of git.
    const GIT: &str = "git";
    /// How the names of the programs it consists of start.
    const PART_OF_GIT: &str = "git-";
    /// The line of a process's status that has the number of its parent.
    const PARENT: &str = "PPid:";

    fn file(id: u32, name: &str) -> PathBuf {
        Path::new(PROCESSES).join(id.to_string()).join(name)
    }

    pub(super) fn is_git(id: u32) -> bool {
        std::fs::read_to_string(file(id, "comm"))
            .is_ok_and(|name| name.trim_end() == GIT || name.starts_with(PART_OF_GIT))
    }

    pub(super) fn directory_of(id: u32) -> std::io::Result<PathBuf> {
        std::fs::read_link(file(id, "cwd"))
    }

    pub(super) fn user_of(id: u32) -> Option<u32> {
        let process = Path::new(PROCESSES).join(id.to_string());
        Some(process.metadata().ok()?.uid())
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
