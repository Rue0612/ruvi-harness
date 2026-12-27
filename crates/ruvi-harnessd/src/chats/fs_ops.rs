//! Directory listing and recursive cleanup helpers for saved chats.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use collective::private_fs::PRIVATE_DIR_MODE;

/// How the directories are named that move up before they are deleted.
const MOVED: &str = ".deleted-";
/// Most times that something new may appear in what is being deleted.
const MOST_LATE: usize = 100;

/// The names in `dir`; none when it doesn't exist.
pub(super) fn names(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let name = |entry: io::Result<fs::DirEntry>| entry.ok()?.file_name().into_string().ok();
    Ok(entries.filter_map(name).collect())
}

/// Deletes `path` and all in it, without following links. An agent or a program
/// wrote part of it: it may have taken away the user's own rights on a
/// directory, and nested more of them than a walk has files or stack for. So
/// what is in a directory moves up before that directory goes.
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_file(path);
    }
    let mut moved = 0;
    let mut late = 0;
    loop {
        fs::set_permissions(path, Permissions::from_mode(PRIVATE_DIR_MODE))?;
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            // Of the entry itself, never of what a link names.
            if entry.file_type()?.is_dir() {
                remove_level(&entry.path(), path, &mut moved)?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
        match fs::remove_dir(path) {
            // What moved up, or what a program that just ends still wrote.
            Err(err) if err.kind() == io::ErrorKind::DirectoryNotEmpty => {
                late += usize::from(moved == 0);
                if late > MOST_LATE {
                    return Err(err);
                }
                moved = 0;
            }
            removed => return removed,
        }
    }
}

/// Deletes the directory `dir` in `top`, after what is in it moved to `top`.
fn remove_level(dir: &Path, top: &Path, moved: &mut usize) -> io::Result<()> {
    fs::set_permissions(dir, Permissions::from_mode(PRIVATE_DIR_MODE))?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            fs::remove_file(entry.path())?;
            continue;
        }
        // Its owner can only move it with every right on it.
        fs::set_permissions(entry.path(), Permissions::from_mode(PRIVATE_DIR_MODE))?;
        let free = loop {
            let free = top.join(format!("{MOVED}{moved}"));
            *moved += 1;
            if fs::symlink_metadata(&free).is_err() {
                break free;
            }
        };
        fs::rename(entry.path(), free)?;
    }
    fs::remove_dir(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deeper than any path, than the open files of a process and than its
    /// stack would let a walk go.
    const DEPTH: usize = 40_000;

    #[test]
    fn a_very_deep_tree_is_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let (tree, inner) = (tmp.path().join("tree"), tmp.path().join("inner"));
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("secret"), "x").unwrap();
        for _ in 0..DEPTH {
            fs::rename(&tree, &inner).unwrap();
            fs::create_dir(&tree).unwrap();
            fs::rename(&inner, tree.join("d")).unwrap();
        }
        remove_tree(&tree).unwrap();
        assert!(!tree.exists());
    }

    #[test]
    fn what_a_link_names_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let (tree, other) = (tmp.path().join("tree"), tmp.path().join("other"));
        fs::create_dir_all(tree.join("in/closed")).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(other.join("file"), "x").unwrap();
        fs::write(tree.join("in/closed/0"), "x").unwrap();
        fs::set_permissions(tree.join("in/closed"), Permissions::from_mode(0o000)).unwrap();
        std::os::unix::fs::symlink(&other, tree.join("in/link")).unwrap();
        remove_tree(&tree).unwrap();
        assert!(!tree.exists());
        assert!(other.join("file").exists());
        assert_eq!(
            remove_tree(&tree).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
