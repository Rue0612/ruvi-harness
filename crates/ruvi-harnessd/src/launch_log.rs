//! Preserves a bounded tail of `agent.log` when an agent fails to launch,
//! before the supervisor removes its sandbox directory.

use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use crate::agent_home::PRIVATE_FILE_MODE;
use crate::agents::AGENT_LOG;
use crate::supervisor::{AGENT_ERROR, RpcError};

/// Directory under `data_dir` holding bounded stderr logs of failed launches.
const LAUNCH_LOGS_DIR: &str = "launch-logs";
/// Maximum bytes copied from the tail of `agent.log` to the preserved file.
const MAX_PRESERVED_LOG_BYTES: usize = 64 * 1024;
/// Maximum non-empty lines included in the inline diagnostic summary.
const MAX_SUMMARY_LINES: usize = 3;
/// Maximum characters included in the inline diagnostic summary.
const MAX_SUMMARY_CHARS: usize = 240;

/// Result of preserving a failed launch's stderr log.
pub(crate) struct PreservedLog {
    /// Owner-only (`0600`) file where the bounded tail was saved.
    pub(crate) path: PathBuf,
    /// Short single-line summary of the last few non-empty lines.
    pub(crate) summary: String,
}

/// If `err` is an [`AGENT_ERROR`] and `agent_dir/agent.log` has non-empty
/// output, copies a bounded tail into `data_dir/launch-logs/<project>/<id>.log`
/// with `0600` permissions and appends a short diagnostic note + log path to
/// the error message.
pub(crate) fn enrich_agent_error(
    data_dir: &Path,
    project: &str,
    agent_id: &str,
    agent_dir: &Path,
    err: RpcError,
) -> RpcError {
    let (code, message) = err;
    if code != AGENT_ERROR {
        return (code, message);
    }
    let Some(preserved) = preserve_failure_log(data_dir, project, agent_id, agent_dir) else {
        return (code, message);
    };
    let enriched = if !preserved.summary.is_empty() && !message.contains(&preserved.summary) {
        format!(
            "{message} (stderr: {}; log: {})",
            preserved.summary,
            preserved.path.display()
        )
    } else {
        format!("{message} (log: {})", preserved.path.display())
    };
    (code, enriched)
}

/// Copies a bounded tail of `agent_dir/agent.log` to a private (`0600`) file
/// under `data_dir/launch-logs/<project>/<agent_id>.log`.
///
/// Returns `None` if `agent.log` is missing, non-regular, empty, or cannot be
/// copied safely.
pub(crate) fn preserve_failure_log(
    data_dir: &Path,
    project: &str,
    agent_id: &str,
    agent_dir: &Path,
) -> Option<PreservedLog> {
    if !is_safe_segment(project) || !is_safe_segment(agent_id) {
        return None;
    }
    let tail = read_bounded_tail(&agent_dir.join(AGENT_LOG), MAX_PRESERVED_LOG_BYTES).ok()?;
    let text = lossy_utf8_tail(&tail);
    let summary = summarize_tail(&text);
    if summary.is_empty() {
        return None;
    }
    let logs_root = data_dir.join(LAUNCH_LOGS_DIR);
    ensure_private_dir(&logs_root).ok()?;
    let project_dir = logs_root.join(project);
    ensure_private_dir(&project_dir).ok()?;
    let dest = project_dir.join(format!("{agent_id}.log"));
    write_private_file(&dest, text.as_bytes()).ok()?;
    Some(PreservedLog {
        path: dest,
        summary,
    })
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
mod tests {
    use ruvi_harness_sandbox::private_fs::PRIVATE_DIR_MODE;

    use super::*;
    use crate::supervisor::CHAT_ERROR;

    fn mode(path: &Path) -> u32 {
        const PERM_BITS: u32 = 0o777;
        fs::metadata(path).unwrap().permissions().mode() & PERM_BITS
    }

    #[test]
    fn preserves_bounded_log_with_private_permissions_and_enriches_error() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let agent_dir = data_dir.join("agents/proj/agent-1");
        fs::create_dir_all(&agent_dir).unwrap();
        let mut big = "old line\n".repeat(10_000);
        big.push_str("line A\nline B\nfatal: boom\n");
        fs::write(agent_dir.join(AGENT_LOG), &big).unwrap();

        let (code, msg) = enrich_agent_error(
            &data_dir,
            "proj",
            "agent-1",
            &agent_dir,
            (AGENT_ERROR, "backend failed".to_owned()),
        );
        fs::remove_dir_all(&agent_dir).unwrap();

        assert_eq!(code, AGENT_ERROR);
        assert!(msg.contains("backend failed"), "{msg}");
        assert!(msg.contains("line A | line B | fatal: boom"), "{msg}");
        let saved = data_dir.join("launch-logs/proj/agent-1.log");
        assert!(msg.contains(&saved.display().to_string()), "{msg}");
        assert!(saved.exists());
        assert_eq!(mode(&data_dir.join("launch-logs")), PRIVATE_DIR_MODE);
        assert_eq!(mode(&data_dir.join("launch-logs/proj")), PRIVATE_DIR_MODE);
        assert_eq!(mode(&saved), PRIVATE_FILE_MODE);
        let kept = fs::read_to_string(&saved).unwrap();
        assert!(kept.len() <= MAX_PRESERVED_LOG_BYTES);
        assert!(kept.ends_with("fatal: boom\n"));
    }

    #[test]
    fn skips_empty_or_missing_logs_and_non_agent_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let agent_dir = data_dir.join("agents/proj/agent-2");
        fs::create_dir_all(&agent_dir).unwrap();

        let err = enrich_agent_error(
            &data_dir,
            "proj",
            "agent-2",
            &agent_dir,
            (AGENT_ERROR, "launch failed".to_owned()),
        );
        assert_eq!(err, (AGENT_ERROR, "launch failed".to_owned()));

        fs::write(agent_dir.join(AGENT_LOG), "   \n\n").unwrap();
        let err = enrich_agent_error(
            &data_dir,
            "proj",
            "agent-2",
            &agent_dir,
            (AGENT_ERROR, "launch failed".to_owned()),
        );
        assert_eq!(err, (AGENT_ERROR, "launch failed".to_owned()));

        fs::write(agent_dir.join(AGENT_LOG), "real error\n").unwrap();
        let err = enrich_agent_error(
            &data_dir,
            "proj",
            "agent-2",
            &agent_dir,
            (CHAT_ERROR, "chat store failed".to_owned()),
        );
        assert_eq!(err, (CHAT_ERROR, "chat store failed".to_owned()));
    }

    #[test]
    fn avoids_duplicating_stderr_snippet_already_in_error_message() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let agent_dir = data_dir.join("agents/proj/agent-3");
        fs::create_dir_all(&agent_dir).unwrap();
        fs::write(agent_dir.join(AGENT_LOG), "missing token\n").unwrap();

        let (_, msg) = enrich_agent_error(
            &data_dir,
            "proj",
            "agent-3",
            &agent_dir,
            (AGENT_ERROR, "driver failed: missing token".to_owned()),
        );
        assert!(!msg.contains("stderr:"), "{msg}");
        assert!(msg.contains("log:"), "{msg}");
    }

    #[test]
    fn refuses_symlink_agent_log() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let agent_dir = data_dir.join("agents/proj/agent-4");
        fs::create_dir_all(&agent_dir).unwrap();
        let outside = tmp.path().join("secret.txt");
        fs::write(&outside, "top-secret\n").unwrap();
        std::os::unix::fs::symlink(&outside, agent_dir.join(AGENT_LOG)).unwrap();

        assert!(preserve_failure_log(&data_dir, "proj", "agent-4", &agent_dir).is_none());
    }
}
