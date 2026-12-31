//! Output-budgeted batched Zone C file reads for [`crate::agent_surgical::ZoneCReader`].
//!
//! Runs one POSIX `sh` invocation per chunk of up to [`MAX_BATCH_PATHS`] paths,
//! staging each file through `head -c` into the command's private `$TMPDIR` and
//! emitting length-prefixed binary-safe frames (`OK <len>\n<bytes>`, `ERR\n`,
//! `BIG\n`, or `STOP\n`). A 12 MiB output budget per batch keeps stdout well
//! below Zone C's 16 MiB stream cap while always allowing at least one file per
//! batch so the loop always makes forward progress.

use ruvi_harness_sandbox::DEFAULT_CONSOLE_TIMEOUT;

use crate::agent_zone_c::{CommandSetup, RawRun, ZoneCCommand};
use crate::quotas::LeaseKind;

/// Shell program that runs the batched reader inside Zone C.
const BATCH_READ_PROGRAM: &str = "sh";
/// Maximum paths passed to a single batched Zone C invocation.
pub(crate) const MAX_BATCH_PATHS: usize = 256;
/// Cumulative stdout budget per batch (12 MiB), leaving headroom below
/// `MAX_ZONE_C_OUTPUT_BYTES` (16 MiB).
pub(crate) const BATCH_OUTPUT_BUDGET: usize = 12 * 1024 * 1024;
/// Exit code of a batch shell run that completed normally.
const EXIT_OK: i32 = 0;
/// Frame header prefix for a successfully read file, followed by byte length.
const FRAME_OK_PREFIX: &[u8] = b"OK ";
/// Frame header for an unreadable path, directory, or missing target.
const FRAME_ERR: &[u8] = b"ERR";
/// Frame header for a file larger than the requested byte limit.
const FRAME_BIG: &[u8] = b"BIG";
/// Frame header signaling that the batch stopped to stay within its output budget.
const FRAME_STOP: &[u8] = b"STOP";

/// POSIX `sh` script that reads positional path arguments after `--`, staging
/// each regular file in `$TMPDIR` with `head -c` and emitting length-prefixed
/// frames until done or the output budget would be exceeded.
const BATCH_READ_SCRIPT: &str = r#"
limit=$1
probe=$2
budget=$3
shift 4
tmp="$TMPDIR/batch.bin"
emitted=0
count=0
for p do
  if [ -f "$p" ] && head -c "$probe" -- "$p" > "$tmp" 2>/dev/null; then
    n=$(( $(wc -c < "$tmp") ))
    if [ "$n" -gt "$limit" ]; then
      printf 'BIG\n'
      emitted=$(( emitted + 4 ))
      count=$(( count + 1 ))
    else
      header="OK $n"
      frame=$(( ${#header} + 1 + n ))
      if [ "$count" -gt 0 ] && [ $(( emitted + frame )) -gt "$budget" ]; then
        printf 'STOP\n'
        exit 0
      fi
      printf '%s\n' "$header"
      cat "$tmp"
      emitted=$(( emitted + frame ))
      count=$(( count + 1 ))
    fi
  else
    printf 'ERR\n'
    emitted=$(( emitted + 4 ))
    count=$(( count + 1 ))
  fi
done
"#;

/// Outcome of parsing one batch's framed stdout stream.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BatchParse {
    /// Results decoded for the prefix of the batch's paths before completion or `STOP`.
    pub(crate) results: Vec<Result<Vec<u8>, String>>,
    /// Whether the batch ended cleanly with a `STOP` frame before processing all paths.
    pub(crate) stopped: bool,
    /// Whether the frame stream was truncated or malformed.
    pub(crate) malformed: bool,
}

/// Reads `paths` in chunks inside `zone`, returning one result per path in order.
pub(crate) fn read_batch_in_zone(
    zone: &ZoneCCommand,
    paths: &[&str],
    limit: u32,
) -> Vec<Result<Vec<u8>, String>> {
    let setup = CommandSetup {
        program: BATCH_READ_PROGRAM,
        target_dir: None,
        home: None,
        fixed: &[],
        env: &[],
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        place: LeaseKind::Small,
    };
    read_batch_with(paths, limit, MAX_BATCH_PATHS, BATCH_OUTPUT_BUDGET, |args| {
        zone.run_bytes(&setup, args)
    })
}

/// Builds the `sh` argv for one batch chunk, placing all `paths` after `--`.
pub(crate) fn batch_read_args(paths: &[&str], limit: u32, budget: usize) -> Vec<String> {
    let probe = u64::from(limit) + 1;
    let mut args = Vec::with_capacity(paths.len() + 7);
    args.push("-c".to_owned());
    args.push(BATCH_READ_SCRIPT.to_owned());
    args.push("batch-read".to_owned());
    args.push(limit.to_string());
    args.push(probe.to_string());
    args.push(budget.to_string());
    args.push("--".to_owned());
    args.extend(paths.iter().map(|&path| path.to_owned()));
    args
}

/// Executes batched reads using `run_batch`, chunking by `max_paths` and rolling
/// over remaining paths whenever a batch stops at `budget`.
pub(crate) fn read_batch_with<F>(
    paths: &[&str],
    limit: u32,
    max_paths: usize,
    budget: usize,
    mut run_batch: F,
) -> Vec<Result<Vec<u8>, String>>
where
    F: FnMut(&[String]) -> Result<RawRun, String>,
{
    let max_paths = max_paths.max(1);
    let mut results = Vec::with_capacity(paths.len());
    let mut offset = 0;
    while offset < paths.len() {
        let end = (offset + max_paths).min(paths.len());
        let chunk = &paths[offset..end];
        let args = batch_read_args(chunk, limit, budget);
        let run = match run_batch(&args) {
            Ok(run) => run,
            Err(err) => {
                for _ in offset..paths.len() {
                    results.push(Err(err.clone()));
                }
                break;
            }
        };
        if run.timed_out || run.exit_code != Some(EXIT_OK) {
            for &path in chunk {
                results.push(Err(format!("cannot read `{path}`")));
            }
            offset = end;
            continue;
        }
        let parsed = parse_batch_frames(&run.stdout, chunk, limit);
        let consumed = parsed.results.len();
        results.extend(parsed.results);
        if parsed.stopped && consumed > 0 && consumed < chunk.len() {
            offset += consumed;
            continue;
        }
        if parsed.malformed || consumed < chunk.len() {
            for &path in &chunk[consumed..] {
                results.push(Err(format!("cannot read `{path}`")));
            }
        }
        offset = end;
    }
    results
}

/// Parses the length-prefixed frame stream emitted by [`BATCH_READ_SCRIPT`].
pub(crate) fn parse_batch_frames(stdout: &[u8], paths: &[&str], limit: u32) -> BatchParse {
    let mut results = Vec::with_capacity(paths.len());
    let mut rest = stdout;
    for &path in paths {
        let Some(nl) = rest.iter().position(|&b| b == b'\n') else {
            return BatchParse {
                results,
                stopped: false,
                malformed: true,
            };
        };
        let header = &rest[..nl];
        rest = &rest[nl + 1..];
        if header == FRAME_ERR {
            results.push(Err(format!("cannot read `{path}`")));
        } else if header == FRAME_BIG {
            results.push(Err(format!("`{path}` is larger than {limit} bytes")));
        } else if header == FRAME_STOP {
            return BatchParse {
                results,
                stopped: true,
                malformed: false,
            };
        } else if let Some(len) = parse_ok_len(header, limit, rest.len()) {
            results.push(Ok(rest[..len].to_vec()));
            rest = &rest[len..];
        } else {
            return BatchParse {
                results,
                stopped: false,
                malformed: true,
            };
        }
    }
    BatchParse {
        results,
        stopped: false,
        malformed: !rest.is_empty(),
    }
}

/// Parses an `OK <len>` header and verifies that `<len>` fits both `limit` and
/// the remaining byte slice.
fn parse_ok_len(header: &[u8], limit: u32, available: usize) -> Option<usize> {
    let len_bytes = header.strip_prefix(FRAME_OK_PREFIX)?;
    let len_str = std::str::from_utf8(len_bytes).ok()?;
    let len = len_str.parse::<usize>().ok()?;
    let within_limit = u32::try_from(len).is_ok_and(|n| n <= limit);
    (within_limit && len <= available).then_some(len)
}

#[cfg(test)]
#[path = "agent_surgical_batch_tests.rs"]
mod tests;
