//! Process execution, timeout handling, temporary mount-guard directory
//! creation, and `$PATH` lookup for `bwrap` launchers.

#[cfg(target_os = "linux")]
use std::collections::hash_map::RandomState;
use std::ffi::OsStr;
use std::fs;
#[cfg(target_os = "linux")]
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::bwrap::RunOutcome;
use crate::run_stop::{PipesClosed, RunStop};
use crate::running::{Launch, Output, Pipes, Running};

/// Maximum captured bytes per output stream (`stdout` and `stderr`) for a
/// Zone C command (16 MiB). Bytes beyond this cap are drained to `io::sink()`
/// so a noisy command can neither OOM Zone B nor stall on `SIGPIPE`.
pub const MAX_ZONE_C_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// Fallback wait slice only when a child explicitly closed stdout/stderr before
/// exiting and has not yet been reaped.
const POST_EOF_REAP_POLL: Duration = Duration::from_millis(5);
/// Total pipe readers (`stdout` + `stderr`) signaling the exit [`Condvar`].
const PIPE_READER_COUNT: u8 = 2;
/// Prefix of the temporary empty directory used for read-only missing guards.
#[cfg(target_os = "linux")]
const EMPTY_GUARD_DIR_PREFIX: &str = "ruvi-ro-empty";
/// Prefix of the per-user private parent directory used when `tmp_dir`'s parent
/// is not already owner-only (`0700`).
#[cfg(target_os = "linux")]
const GUARD_PARENT_PREFIX: &str = "ruvi-ro-guards";
/// Permissions of an empty read-only mount guard directory.
#[cfg(target_os = "linux")]
const GUARD_DIR_MODE: u32 = 0o500;
/// Permissions of the private parent directory holding mount guards.
#[cfg(target_os = "linux")]
const GUARD_PARENT_MODE: u32 = 0o700;
/// Maximum collision retries when creating a unique empty guard directory.
#[cfg(target_os = "linux")]
const MAX_GUARD_DIR_ATTEMPTS: usize = 32;

#[cfg(target_os = "linux")]
static GUARD_SEQ: AtomicU64 = AtomicU64::new(1);

/// Creates an empty `0500` mount-guard directory inside a private `0700` parent
/// owned by the current effective UID (never directly inside world-writable
/// `/tmp` with a predictable path).
#[cfg(target_os = "linux")]
pub(crate) fn create_empty_guard_dir(tmp_dir: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;

    let parent = resolve_private_guard_parent(tmp_dir)?;
    let pid = std::process::id();
    for _ in 0..MAX_GUARD_DIR_ATTEMPTS {
        let seq = GUARD_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u32(pid);
        hasher.write_u64(seq);
        let nonce = hasher.finish();
        let path = parent.join(format!("{EMPTY_GUARD_DIR_PREFIX}-{pid}-{seq}-{nonce:016x}"));
        let mut builder = fs::DirBuilder::new();
        builder.mode(GUARD_DIR_MODE);
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique empty guard directory",
    ))
}

#[cfg(target_os = "linux")]
fn resolve_private_guard_parent(tmp_dir: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;

    let uid = rustix::process::geteuid().as_raw();
    if let Some(parent) = tmp_dir.parent()
        && is_private_owned_dir(parent, uid)
    {
        return Ok(parent.to_path_buf());
    }
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        let runtime_path = PathBuf::from(runtime_dir);
        if runtime_path.is_absolute() && is_private_owned_dir(&runtime_path, uid) {
            return Ok(runtime_path);
        }
    }
    let fallback = std::env::temp_dir().join(format!("{GUARD_PARENT_PREFIX}-{uid}"));
    match fs::symlink_metadata(&fallback) {
        Ok(_) => {
            if !is_private_owned_dir(&fallback, uid) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "guard parent directory is not a private owner-only directory",
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.mode(GUARD_PARENT_MODE);
            if let Err(create_err) = builder.create(&fallback)
                && create_err.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(create_err);
            }
            if !is_private_owned_dir(&fallback, uid) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "guard parent directory is not a private owner-only directory",
                ));
            }
        }
        Err(err) => return Err(err),
    }
    Ok(fallback)
}

/// Number of low-order mode bits covering group and other permissions (`rwx` × 2).
#[cfg(target_os = "linux")]
const OWNER_ONLY_PERM_SHIFT: u32 = 6;

#[cfg(target_os = "linux")]
fn is_private_owned_dir(path: &Path, expected_uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    !meta.file_type().is_symlink()
        && meta.file_type().is_dir()
        && meta.uid() == expected_uid
        && meta.mode().trailing_zeros() >= OWNER_ONLY_PERM_SHIFT
}

/// Reads at most `cap` bytes from `pipe` and drains any remaining bytes into
/// [`io::sink`] so the child does not stall on a full pipe buffer.
pub(crate) fn read_capped_and_drain<R: Read>(mut pipe: R, cap: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let limit = u64::try_from(cap).unwrap_or(u64::MAX);
    let _ = pipe.by_ref().take(limit).read_to_end(&mut buf);
    let _ = io::copy(&mut pipe, &mut io::sink());
    buf
}

/// Starts `program`, captures capped `stdout`/`stderr`, and waits via a
/// pipe-EOF [`Condvar`] (no 10 ms sleep polling) up to `timeout`, or until
/// `stop` ends it.
pub(crate) fn wait_with_timeout(
    program: &mut impl Launch,
    timeout: Duration,
    input: Option<Vec<u8>>,
    stop: &RunStop,
) -> io::Result<RunOutcome> {
    use std::io::Write as _;
    let mut child = program.launch(Pipes {
        stdin: input.is_some(),
        stdout: Output::Pipe,
        stderr: Output::Pipe,
    })?;
    // Fed from its own thread, so a child that stops reading cannot block
    // the timeout; closing the pipe after it is the child's end of input.
    let writer = input.and_then(|bytes| {
        let mut stdin = child.stdin.take()?;
        Some(std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        }))
    });
    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("bwrap child missing piped stdout"))?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("bwrap child missing piped stderr"))?;

    let done = Arc::new((Mutex::new(0u8), Condvar::new()));
    let out_done = Arc::clone(&done);
    let out_reader = std::thread::spawn(move || {
        let buf = read_capped_and_drain(stdout_pipe, MAX_ZONE_C_OUTPUT_BYTES);
        signal_pipe_eof(&out_done);
        buf
    });
    let err_done = Arc::clone(&done);
    let err_reader = std::thread::spawn(move || {
        let buf = read_capped_and_drain(stderr_pipe, MAX_ZONE_C_OUTPUT_BYTES);
        signal_pipe_eof(&err_done);
        buf
    });

    stop.watch(&done);
    let deadline = Instant::now() + timeout;
    let (status, timed_out) = wait_child_until(&mut child, &done, deadline, stop)?;
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(RunOutcome {
        exit_code: if timed_out { None } else { status.code() },
        stdout,
        stderr,
        timed_out,
    })
}

fn signal_pipe_eof(done: &PipesClosed) {
    let mut count = done.0.lock().unwrap_or_else(PoisonError::into_inner);
    *count = count.saturating_add(1);
    done.1.notify_all();
}

fn wait_child_until(
    child: &mut Running,
    done: &PipesClosed,
    deadline: Instant,
    stop: &RunStop,
) -> io::Result<(std::process::ExitStatus, bool)> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((status, false));
        }
        let now = Instant::now();
        let timed_out = now >= deadline;
        let count = done.0.lock().unwrap_or_else(PoisonError::into_inner);
        if timed_out || stop.is_stopped() {
            drop(count);
            let _ = child.kill();
            return Ok((child.wait()?, timed_out));
        }
        if *count < PIPE_READER_COUNT {
            let remaining = deadline.saturating_duration_since(now);
            let (guard, _) = done
                .1
                .wait_timeout(count, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            drop(guard);
            continue;
        }
        drop(count);
        std::thread::yield_now();
        if let Some(status) = child.try_wait()? {
            return Ok((status, false));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = child.kill();
            return Ok((child.wait()?, true));
        }
        std::thread::sleep(remaining.min(POST_EOF_REAP_POLL));
    }
}

/// The first executable file `name` in the absolute directories of `path_var`.
/// Relative entries are ignored: they depend on the working directory.
#[must_use]
pub fn find_executable(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in std::env::split_paths(path_var) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// An entry that depends on the working directory finds nothing, though
    /// the program is there.
    #[test]
    fn only_absolute_directories_are_searched() {
        let program = std::env::current_exe().unwrap();
        let (dir, name) = (program.parent().unwrap(), program.file_name().unwrap());
        let name = name.to_str().unwrap();
        let here = std::env::current_dir().unwrap();
        let to_root: PathBuf = here.components().skip(1).map(|_| "..").collect();
        let relative = to_root.join(dir.strip_prefix("/").unwrap());
        assert!(relative.join(name).is_file(), "{}", relative.display());
        assert_eq!(find_executable(name, Some(relative.as_os_str())), None);
        let both = std::env::join_paths([relative.as_path(), dir]).unwrap();
        assert_eq!(find_executable(name, Some(&both)), Some(program));
    }
}
