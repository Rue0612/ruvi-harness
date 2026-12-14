//! Symlink-safe component-wise path canonicalization inside a confined root.
//!
//! Prevents "Overpatch"-style path escapes where relative `..` segments or
//! symlinks inside a writable worktree (including symlinks followed by
//! non-existent child segments) redirect writes outside the sandbox root.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Maximum number of symlink hops resolved while walking a path (matches
/// Linux `MAXSYMLINKS`).
pub const MAX_SYMLINK_DEPTH: usize = 40;

/// Why a path could not be confined inside `root`.
#[derive(Debug, thiserror::Error)]
pub enum PathEscapeError {
    /// A path contained an interior null byte (`\0`).
    #[error("path contains a null byte")]
    NullByte,
    /// The confinement root directory does not exist.
    #[error("confinement root `{0}` does not exist")]
    RootNotFound(PathBuf),
    /// Resolved path lands outside the confinement root.
    #[error("path `{candidate}` escapes confinement root `{root}`")]
    EscapesRoot {
        /// Candidate path that was rejected.
        candidate: PathBuf,
        /// Canonical confinement root.
        root: PathBuf,
    },
    /// Too many symlink indirections encountered while resolving a path.
    #[error("symlink loop or depth limit exceeded at `{0}`")]
    SymlinkLoop(PathBuf),
    /// Filesystem metadata or link-read failure.
    #[error(transparent)]
    Io(#[from] io::Error),
}

enum Step {
    Prefix(OsString),
    Root,
    Cur,
    Parent,
    Normal(OsString),
}

/// Resolves `candidate` component-by-component and returns its canonical path
/// only if it remains strictly inside `root` (even when trailing components do
/// not exist yet).
pub fn confine_path(root: &Path, candidate: &Path) -> Result<PathBuf, PathEscapeError> {
    reject_null_bytes(root)?;
    reject_null_bytes(candidate)?;

    let canon_root = fs::canonicalize(root).map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            PathEscapeError::RootNotFound(root.to_path_buf())
        } else {
            PathEscapeError::Io(err)
        }
    })?;

    let mut current = if candidate.is_absolute() {
        PathBuf::new()
    } else {
        canon_root.clone()
    };
    let mut queue = VecDeque::new();
    push_back_components(&mut queue, candidate);

    let mut symlink_hops = 0usize;
    let mut missing_depth = 0usize;

    while let Some(step) = queue.pop_front() {
        match step {
            Step::Prefix(prefix) => {
                current.push(prefix);
                missing_depth = 0;
            }
            Step::Root => {
                current.push(std::path::MAIN_SEPARATOR_STR);
                missing_depth = 0;
            }
            Step::Cur => {}
            Step::Parent => {
                current.pop();
                missing_depth = missing_depth.saturating_sub(1);
            }
            Step::Normal(segment) => {
                current.push(&segment);
                if missing_depth > 0 {
                    missing_depth += 1;
                    continue;
                }
                match fs::symlink_metadata(&current) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        symlink_hops += 1;
                        if symlink_hops > MAX_SYMLINK_DEPTH {
                            return Err(PathEscapeError::SymlinkLoop(current));
                        }
                        let target = fs::read_link(&current)?;
                        reject_null_bytes(&target)?;
                        current.pop();
                        if target.is_absolute() {
                            current.clear();
                        }
                        push_front_components(&mut queue, &target);
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {
                        missing_depth = 1;
                    }
                    Err(err) => return Err(PathEscapeError::Io(err)),
                }
            }
        }
    }

    if !current.starts_with(&canon_root) {
        return Err(PathEscapeError::EscapesRoot {
            candidate: candidate.to_path_buf(),
            root: canon_root,
        });
    }
    Ok(current)
}

fn reject_null_bytes(path: &Path) -> Result<(), PathEscapeError> {
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        Err(PathEscapeError::NullByte)
    } else {
        Ok(())
    }
}

fn to_step(component: Component<'_>) -> Step {
    match component {
        Component::Prefix(p) => Step::Prefix(p.as_os_str().to_os_string()),
        Component::RootDir => Step::Root,
        Component::CurDir => Step::Cur,
        Component::ParentDir => Step::Parent,
        Component::Normal(s) => Step::Normal(s.to_os_string()),
    }
}

fn push_back_components(queue: &mut VecDeque<Step>, path: &Path) {
    for component in path.components() {
        queue.push_back(to_step(component));
    }
}

fn push_front_components(queue: &mut VecDeque<Step>, path: &Path) {
    let steps: Vec<Step> = path.components().map(to_step).collect();
    for step in steps.into_iter().rev() {
        queue.push_front(step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_existing_and_nonexistent_paths_inside_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("worktree");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();

        let existing = confine_path(&root, Path::new("src/lib.rs")).unwrap();
        assert_eq!(
            existing,
            fs::canonicalize(&root).unwrap().join("src/lib.rs")
        );

        let missing = confine_path(&root, Path::new("src/new_mod/sub.rs")).unwrap();
        assert_eq!(
            missing,
            fs::canonicalize(&root).unwrap().join("src/new_mod/sub.rs")
        );

        let via_abs = confine_path(&root, &root.join("src/../Cargo.toml")).unwrap();
        assert_eq!(via_abs, fs::canonicalize(&root).unwrap().join("Cargo.toml"));
    }

    #[test]
    fn rejects_traversal_absolute_outside_and_null_byte_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("worktree");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();

        assert!(matches!(
            confine_path(&root, Path::new("../outside/secret.txt")),
            Err(PathEscapeError::EscapesRoot { .. })
        ));
        assert!(matches!(
            confine_path(&root, &outside.join("secret.txt")),
            Err(PathEscapeError::EscapesRoot { .. })
        ));
        assert!(matches!(
            confine_path(&root, Path::new("missing/../../outside/x")),
            Err(PathEscapeError::EscapesRoot { .. })
        ));
        assert!(matches!(
            confine_path(&root, Path::new("a\0b")),
            Err(PathEscapeError::NullByte)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape_with_existing_or_missing_targets_and_loops() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("worktree");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("real.txt"), "secret").unwrap();

        symlink(outside.join("real.txt"), root.join("file_link")).unwrap();
        symlink(&outside, root.join("sub/dir_link")).unwrap();
        symlink("loop_b", root.join("loop_a")).unwrap();
        symlink("loop_a", root.join("loop_b")).unwrap();

        assert!(matches!(
            confine_path(&root, Path::new("file_link")),
            Err(PathEscapeError::EscapesRoot { .. })
        ));
        // Classic Overpatch pattern: symlinked directory followed by missing child file.
        assert!(matches!(
            confine_path(&root, Path::new("sub/dir_link/new_dir/payload.txt")),
            Err(PathEscapeError::EscapesRoot { .. })
        ));
        assert!(matches!(
            confine_path(&root, Path::new("loop_a")),
            Err(PathEscapeError::SymlinkLoop(_))
        ));

        // Relative symlink staying inside root must succeed.
        symlink("../src_real.txt", root.join("sub/ok_link")).unwrap();
        let resolved = confine_path(&root, Path::new("sub/ok_link")).unwrap();
        assert_eq!(
            resolved,
            fs::canonicalize(&root).unwrap().join("src_real.txt")
        );
    }
}
