//! The persistent `git cat-file --batch-command` process of one repository.
//!
//! One process serves every read: `info` answers an object's type and size,
//! so the size cap is checked before `contents` asks for the bytes. Only
//! [`ObjectId`]s (and the fixed `^{tree}` peel) are written to it. Any
//! unexpected answer, an exit or a missed deadline is an error, after which
//! the caller drops the process and the next read starts a new one.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

use super::confine::ReaderSandbox;
use super::error::GitReadError;
use super::object_id::ObjectId;
use super::watchdog::Watchdog;
use crate::backend::spawner::spawn_on_spawner_thread;

/// Name of the batch process in errors.
const COMMAND: &str = "cat-file";
/// Arguments of the batch process. Without `--buffer`, git flushes after
/// every command.
const BATCH_ARGS: &[&str] = &["cat-file", "--batch-command"];
/// Longest accepted header line (`<id> <type> <size>\n`, or the request
/// followed by `missing`).
const MAX_HEADER_BYTES: u64 = 256;
/// Batch answer for an object that does not exist.
const MISSING: &str = "missing";
/// Batch answer for a name that matches several objects.
const AMBIGUOUS: &str = "ambiguous";
/// The peel suffix that names a commit's tree.
const PEEL_TREE: &str = "^{tree}";
/// Ends every request and every object's contents.
const LINE_END: u8 = b'\n';

/// What a request names.
#[derive(Clone, Copy, Debug)]
pub enum Query {
    /// The object itself.
    Object(ObjectId),
    /// The tree of a commit (or of a tag pointing at one).
    TreeOf(ObjectId),
}

impl Query {
    fn text(self) -> String {
        match self {
            Self::Object(id) => id.to_string(),
            Self::TreeOf(id) => format!("{id}{PEEL_TREE}"),
        }
    }
}

/// An object's header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// The object's id (after peeling).
    pub id: ObjectId,
    /// `blob`, `tree`, `commit` or `tag`.
    pub kind: String,
    /// Its size in bytes.
    pub size: u64,
}

/// A running batch process.
pub struct BatchProcess {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    watchdog: Watchdog,
    timeout: Duration,
}

impl BatchProcess {
    /// Starts the confined batch process; each request must answer within
    /// `timeout`.
    pub fn spawn(sandbox: &ReaderSandbox, timeout: Duration) -> Result<Self, GitReadError> {
        Self::start(sandbox.command(BATCH_ARGS), timeout)
    }

    /// The process outlives the thread that asks for it, so it is forked from
    /// the spawner thread: `bwrap --die-with-parent` would otherwise kill it
    /// when that thread ends.
    fn start(mut command: Command, timeout: Duration) -> Result<Self, GitReadError> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child =
            spawn_on_spawner_thread(&mut command).map_err(|source| GitReadError::Spawn {
                command: COMMAND,
                source,
            })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(protocol("no pipes"));
        };
        Ok(Self {
            stdin,
            stdout: BufReader::new(stdout),
            watchdog: Watchdog::spawn(child),
            timeout,
        })
    }

    /// The header of what `query` names, `None` when it does not exist.
    pub fn info(&mut self, query: Query) -> Result<Option<Header>, GitReadError> {
        self.request(|process| {
            process.send("info", &query.text())?;
            process.read_header()
        })
    }

    /// The bytes of `id`, which [`BatchProcess::info`] said is a `kind` of
    /// `size` bytes. A different answer is an error.
    pub fn contents(
        &mut self,
        id: ObjectId,
        kind: &str,
        size: u64,
    ) -> Result<Vec<u8>, GitReadError> {
        self.request(|process| {
            process.send("contents", id.as_str())?;
            let header = process
                .read_header()?
                .ok_or_else(|| protocol("object vanished"))?;
            if header.id != id || header.kind != kind || header.size != size {
                return Err(protocol("contents header differs from info"));
            }
            let len = usize::try_from(size).map_err(|_| protocol("size"))?;
            let mut bytes = vec![0; len];
            process
                .stdout
                .read_exact(&mut bytes)
                .map_err(|e| process.io(&e))?;
            let mut end = [0; 1];
            process
                .stdout
                .read_exact(&mut end)
                .map_err(|e| process.io(&e))?;
            if end[0] != LINE_END {
                return Err(protocol("contents not terminated"));
            }
            Ok(bytes)
        })
    }

    /// Runs one request under the deadline.
    fn request<T>(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<T, GitReadError>,
    ) -> Result<T, GitReadError> {
        self.watchdog.arm(self.timeout);
        let result = run(self);
        self.watchdog.disarm();
        if self.watchdog.expired() {
            return Err(GitReadError::Timeout { command: COMMAND });
        }
        result
    }

    fn send(&mut self, verb: &str, object: &str) -> Result<(), GitReadError> {
        let line = format!("{verb} {object}\n");
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|e| self.io(&e))
    }

    fn read_header(&mut self) -> Result<Option<Header>, GitReadError> {
        let mut line = Vec::new();
        let read = self
            .stdout
            .by_ref()
            .take(MAX_HEADER_BYTES)
            .read_until(LINE_END, &mut line)
            .map_err(|e| self.io(&e))?;
        if read == 0 {
            return Err(self.exited());
        }
        if line.pop() != Some(LINE_END) {
            return Err(protocol("header too long"));
        }
        parse_header(&line)
    }

    fn io(&self, err: &std::io::Error) -> GitReadError {
        if self.watchdog.expired() {
            return GitReadError::Timeout { command: COMMAND };
        }
        GitReadError::Failed {
            command: COMMAND,
            detail: err.to_string(),
        }
    }

    fn exited(&self) -> GitReadError {
        if self.watchdog.expired() {
            return GitReadError::Timeout { command: COMMAND };
        }
        protocol("the batch process exited")
    }
}

/// Parses `<id> <type> <size>`, or `<request> missing|ambiguous` (`None`).
pub fn parse_header(line: &[u8]) -> Result<Option<Header>, GitReadError> {
    let line = std::str::from_utf8(line).map_err(|_| protocol("header not UTF-8"))?;
    let fields: Vec<&str> = line.split(' ').collect();
    match fields[..] {
        [_, MISSING | AMBIGUOUS] => Ok(None),
        [id, kind, size] => Ok(Some(Header {
            id: ObjectId::parse(id).map_err(|_| protocol("header id"))?,
            kind: kind.to_owned(),
            size: size.parse().map_err(|_| protocol("header size"))?,
        })),
        _ => Err(protocol("header fields")),
    }
}

fn protocol(detail: &str) -> GitReadError {
    GitReadError::Failed {
        command: COMMAND,
        detail: detail.to_owned(),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// `setpriv` asks for the parent-death signal that `bwrap` asks for.
    #[test]
    fn the_process_outlives_the_thread_that_started_it() {
        let id = "1".repeat(40);
        let script = format!("echo ready; read request; echo '{id} blob 3'");
        let mut command = Command::new("setpriv");
        command.args(["--pdeathsig", "KILL", "sh", "-c", &script]);
        let mut process = std::thread::spawn(move || {
            let mut process = BatchProcess::start(command, Duration::from_secs(10)).unwrap();
            let mut ready = String::new();
            process.stdout.read_line(&mut ready).unwrap();
            process
        })
        .join()
        .unwrap();
        // The signal is sent while the thread ends, a moment after `join`.
        std::thread::sleep(Duration::from_millis(100));
        let id = ObjectId::parse(&id).unwrap();
        let header = process.info(Query::Object(id)).unwrap().unwrap();
        assert_eq!(header.size, 3);
    }
}
