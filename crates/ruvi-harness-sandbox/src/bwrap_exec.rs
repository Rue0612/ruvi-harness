//! Process execution, timeout handling, temporary mount-guard directory
//! creation, and `$PATH` lookup for `bwrap` launchers.

use std::ffi::OsStr;
use std::fs;
#[cfg(target_os = "linux")]
use std::io;
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use crate::bwrap::RunOutcome;

/// Poll interval while waiting for a Zone C child with timeout.
#[cfg(target_os = "linux")]
const TIMEOUT_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Prefix of the temporary empty directory used for read-only missing guards.
#[cfg(target_os = "linux")]
const EMPTY_GUARD_DIR_PREFIX: &str = "ruvi-ro-empty";

#[cfg(target_os = "linux")]
static GUARD_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "linux")]
pub(crate) fn create_empty_guard_dir() -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let seq = GUARD_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "{EMPTY_GUARD_DIR_PREFIX}-{}-{seq}",
        std::process::id()
    ));
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o500);
    builder.create(&path)?;
    Ok(path)
}

#[cfg(target_os = "linux")]
pub(crate) fn wait_with_timeout(
    mut command: std::process::Command,
    timeout: Duration,
    input: Option<Vec<u8>>,
) -> io::Result<RunOutcome> {
    use std::io::{Read, Write};
    use std::time::Instant;
    let mut child = command.spawn()?;
    // Fed from its own thread, so a child that stops reading cannot block
    // the timeout; closing the pipe after it is the child's end of input.
    let writer = input.and_then(|bytes| {
        let mut stdin = child.stdin.take()?;
        Some(std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        }))
    });
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break child.wait()?;
        }
        std::thread::sleep(TIMEOUT_POLL_INTERVAL);
    };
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

pub(crate) fn find_executable(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in std::env::split_paths(path_var) {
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
