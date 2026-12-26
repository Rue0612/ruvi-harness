//! Surfaces a bounded stderr summary from `agent.log` when an agent fails to
//! launch, and—only when `saved_launch_logs_days > 0`—preserves a bounded tail
//! on disk with expiry before the supervisor removes its sandbox directory.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use crate::agent_home::PRIVATE_FILE_MODE;
use crate::agents::AGENT_LOG;
use crate::supervisor::{AGENT_ERROR, RpcError};

/// Directory under `data_dir` holding opt-in bounded stderr logs of failed launches.
const LAUNCH_LOGS_DIR: &str = "launch-logs";
/// Maximum bytes read from the tail of `agent.log`.
const MAX_PRESERVED_LOG_BYTES: usize = 64 * 1024;
/// Maximum non-empty lines included in the inline diagnostic summary.
const MAX_SUMMARY_LINES: usize = 3;
/// Maximum characters included in the inline diagnostic summary.
const MAX_SUMMARY_CHARS: usize = 240;
/// One day.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// If `err` is an [`AGENT_ERROR`] and `agent_dir/agent.log` has non-empty
/// output, appends a short inline stderr summary to the error message.
///
/// Only when `saved_days > 0` does this also write a bounded tail into
/// `data_dir/launch-logs/<project>/<id>.log` with `0600` permissions and
/// include that path in the error message.
pub(crate) fn enrich_agent_error(
    data_dir: &Path,
    project: &str,
    agent_id: &str,
    agent_dir: &Path,
    saved_days: u32,
    err: RpcError,
) -> RpcError {
    let (code, message) = err;
    if code != AGENT_ERROR {
        return (code, message);
    }
    let Ok(tail) = read_bounded_tail(&agent_dir.join(AGENT_LOG), MAX_PRESERVED_LOG_BYTES) else {
        return (code, message);
    };
    let text = lossy_utf8_tail(&tail);
    let summary = summarize_tail(&text);
    if summary.is_empty() {
        return (code, message);
    }
    let saved_path = if saved_days > 0 {
        save_failure_log(data_dir, project, agent_id, text.as_bytes())
    } else {
        None
    };
    let include_summary = !message.contains(&summary);
    let enriched = match (include_summary, saved_path) {
        (true, Some(path)) => format!("{message} (stderr: {summary}; log: {})", path.display()),
        (false, Some(path)) => format!("{message} (log: {})", path.display()),
        (true, None) => format!("{message} (stderr: {summary})"),
        (false, None) => message,
    };
    (code, enriched)
}

/// Writes `content` to a private (`0600`) file under
/// `data_dir/launch-logs/<project>/<agent_id>.log`, refusing symlinks.
fn save_failure_log(
    data_dir: &Path,
    project: &str,
    agent_id: &str,
    content: &[u8],
) -> Option<PathBuf> {
    if !is_safe_segment(project) || !is_safe_segment(agent_id) {
        return None;
    }
    let logs_root = data_dir.join(LAUNCH_LOGS_DIR);
    ensure_private_dir(&logs_root).ok()?;
    let project_dir = logs_root.join(project);
    ensure_private_dir(&project_dir).ok()?;
    let dest = project_dir.join(format!("{agent_id}.log"));
    write_private_file(&dest, content).ok()?;
    Some(dest)
}

/// Deletes every saved launch log under `data_dir/launch-logs` that is at least
/// `days` old (or all of them when `days == 0`), and removes empty directories.
pub(crate) fn tidy_all(data_dir: &Path, days: u32) -> io::Result<()> {
    tidy_all_at(data_dir, days, SystemTime::now())
}

fn tidy_all_at(data_dir: &Path, days: u32, now: SystemTime) -> io::Result<()> {
    let logs_root = data_dir.join(LAUNCH_LOGS_DIR);
    let Ok(root_meta) = fs::symlink_metadata(&logs_root) else {
        return Ok(());
    };
    if !root_meta.file_type().is_dir() {
        return Ok(());
    }
    let max_age = DAY.saturating_mul(days);
    for project_entry in read_dir_entries(&logs_root)? {
        let project_path = project_entry.path();
        let Ok(project_meta) = fs::symlink_metadata(&project_path) else {
            continue;
        };
        if !project_meta.file_type().is_dir() {
            continue;
        }
        tidy_project_dir(&project_path, max_age, now)?;
        let _ = fs::remove_dir(&project_path);
    }
    let _ = fs::remove_dir(&logs_root);
    Ok(())
}

fn tidy_project_dir(project_dir: &Path, max_age: Duration, now: SystemTime) -> io::Result<()> {
    for entry in read_dir_entries(project_dir)? {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let changed = meta.modified()?;
        // One from the future was just written.
        let age = now.duration_since(changed).unwrap_or_default();
        if age < max_age {
            continue;
        }
        match fs::remove_file(&path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    Ok(())
}

fn read_dir_entries(dir: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        entries => entries?.collect(),
    }
}

fn is_safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains('/')
        && !segment.contains('\\')
        && !segment.contains('\0')
}

/// Reads at most `max_bytes` from the end of a regular file at `path`.
fn read_bounded_tail(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing symlink or non-regular launch log",
        ));
    }
    let mut file = File::open(path)?;
    let len = meta.len();
    let cap = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    let truncated = len > cap;
    if truncated {
        file.seek(SeekFrom::Start(len - cap))?;
    }
    let mut buf = Vec::new();
    file.take(cap).read_to_end(&mut buf)?;
    if truncated
        && let Some(pos) = buf.iter().position(|&b| b == b'\n')
        && pos + 1 < buf.len()
    {
        buf.drain(..=pos);
    }
    Ok(buf)
}

/// Decodes `bytes` as UTF-8, skipping any leading continuation bytes left by a
/// mid-codepoint slice.
fn lossy_utf8_tail(bytes: &[u8]) -> String {
    let start = bytes
        .iter()
        .position(|&b| (b & 0b1100_0000) != 0b1000_0000)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

/// Writes `content` to `dest` with `0600` permissions, refusing symlinks.
fn write_private_file(dest: &Path, content: &[u8]) -> io::Result<()> {
    match fs::symlink_metadata(dest) {
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing symlink or non-regular destination log",
            ));
        }
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(PRIVATE_FILE_MODE)
        .open(dest)?;
    file.write_all(content)?;
    file.flush()?;
    fs::set_permissions(dest, Permissions::from_mode(PRIVATE_FILE_MODE))
}

/// Compact single-line summary of the last few non-empty lines of `text`.
fn summarize_tail(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(sanitize_line)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let start = lines.len().saturating_sub(MAX_SUMMARY_LINES);
    let joined = lines[start..].join(" | ");
    truncate_chars(&joined, MAX_SUMMARY_CHARS)
}

fn sanitize_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if ch.is_control() {
            if ch == '\t' {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let keep = max_chars.saturating_sub(3);
    let skip = count - keep;
    let tail: String = text.chars().skip(skip).collect();
    format!("...{tail}")
}

#[cfg(test)]
#[path = "launch_log_tests.rs"]
mod tests;
