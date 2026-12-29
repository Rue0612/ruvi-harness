//! The harness-owned shim repository (`docs/cartography-design.md` §2b).
//!
//! A bare repository whose only content is `objects/info/alternates`, naming
//! the real objects directory. Git reads the shim's own config, refs and
//! attributes, which the harness wrote, and never the repository's: a hostile
//! `.git/config`, `include.path`, `refs/replace` or `.gitattributes` is not
//! even opened.

use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use collective::private_fs::process_tag;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use sha2::{Digest, Sha256};

/// `HEAD` of the shim: an unborn branch (the shim has no refs).
const SHIM_HEAD: &str = "ref: refs/heads/main\n";
/// `config` of the shim: the three lines `git init --bare` writes.
const SHIM_CONFIG: &str =
    "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = true\n";
/// Directories git needs to recognize a bare repository.
const SHIM_DIRS: &[&str] = &["objects/info", "refs"];
/// Files of a git directory.
const HEAD_FILE: &str = "HEAD";
const CONFIG_FILE: &str = "config";
/// The alternates file, relative to an objects directory.
pub const ALTERNATES_FILE: &str = "info/alternates";
/// The shim's alternates file, relative to the shim.
const SHIM_ALTERNATES: &str = "objects/info/alternates";
/// Hex digits of the objects-directory digest that name a shim.
const SHIM_NAME_HEX_LEN: usize = 32;
/// Suffix of a file being written before it is renamed into place.
const TEMP_SUFFIX: &str = ".tmp";
/// Numbers those files, so two threads never write the same one.
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Why a shim cannot serve a repository.
#[derive(Debug, thiserror::Error)]
pub enum ShimError {
    /// The objects directory is missing or is not a directory.
    #[error("objects directory {0} is not a directory")]
    NotADirectory(PathBuf),
    /// The repository borrows objects from another one. Its alternates are
    /// outside the reader's confinement, so it is refused.
    #[error("objects directory {0} has its own alternates, which the shim cannot serve")]
    NestedAlternates(PathBuf),
    /// The path cannot be written as one alternates line.
    #[error("objects directory {0} cannot be named in an alternates file")]
    UnsupportedPath(PathBuf),
    /// Creating the shim failed.
    #[error("cannot write the git shim: {0}")]
    Io(#[from] std::io::Error),
}

/// Creates or refreshes the shim for `objects_dir` under `shim_root`; returns
/// the shim's directory and the canonical objects directories it names.
///
/// `lenders` are the directories that `objects_dir` borrows from, when it belongs
/// to a repository the daemon made. Any other one that borrows is refused.
pub fn prepare(
    shim_root: &Path,
    objects_dir: &Path,
    lenders: &[PathBuf],
) -> Result<(PathBuf, Vec<PathBuf>), ShimError> {
    let objects = canonical_dir(objects_dir)?;
    let mut named = vec![objects.clone()];
    for lender in lenders {
        named.push(canonical_dir(lender)?);
    }
    // The last one borrows from none.
    if let Some(last) = named.last()
        && fs::symlink_metadata(last.join(ALTERNATES_FILE)).is_ok()
    {
        return Err(ShimError::NestedAlternates(last.clone()));
    }
    let mut lines = Vec::new();
    for dir in &named {
        lines.extend(alternates_line(dir)?);
    }
    let shim = shim_root.join(shim_name(&objects));
    ensure_private_dir(shim_root)?;
    ensure_private_dir(&shim)?;
    for dir in SHIM_DIRS {
        ensure_private_dir(&shim.join(dir))?;
    }
    write_atomically(&shim.join(HEAD_FILE), SHIM_HEAD.as_bytes())?;
    write_atomically(&shim.join(CONFIG_FILE), SHIM_CONFIG.as_bytes())?;
    write_atomically(&shim.join(SHIM_ALTERNATES), &lines)?;
    Ok((shim, named))
}

/// `dir` with its links followed, when it is a directory.
fn canonical_dir(dir: &Path) -> Result<PathBuf, ShimError> {
    fs::canonicalize(dir)
        .ok()
        .filter(|path| path.is_dir())
        .ok_or_else(|| ShimError::NotADirectory(dir.to_path_buf()))
}

/// One shim per objects directory, named by a digest of its path.
fn shim_name(objects: &Path) -> String {
    let digest = Sha256::digest(objects.as_os_str().as_encoded_bytes());
    let mut name = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(name, "{byte:02x}");
    }
    name.truncate(SHIM_NAME_HEX_LEN);
    name
}

/// The alternates line for `objects`. Git splits the file on newlines and
/// unquotes a line that starts with `"`; an absolute path never starts with
/// one, so only control characters are refused.
pub(crate) fn alternates_line(objects: &Path) -> Result<Vec<u8>, ShimError> {
    let bytes = objects.as_os_str().as_encoded_bytes();
    if !objects.is_absolute() || bytes.iter().any(u8::is_ascii_control) {
        return Err(ShimError::UnsupportedPath(objects.to_path_buf()));
    }
    let mut line = bytes.to_vec();
    line.push(b'\n');
    Ok(line)
}

/// Writes `contents` to a temporary file of its own and renames it over
/// `path`, so a reader or another writer running concurrently never sees a
/// half-written file.
pub(crate) fn write_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let number = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(".{}-{number}{TEMP_SUFFIX}", process_tag()));
    let temp = PathBuf::from(temp);
    let written = write_synced(&temp, contents).and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

/// Writes `contents` to `path` and waits until the disk has them.
fn write_synced(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

#[cfg(test)]
#[path = "shim_tests.rs"]
mod tests;
