//! A tool's program while it is open: one call at a time, each with a limit.

use std::io::{BufReader, Write as _};
use std::process::{ChildStdin, ChildStdout};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::LongRun;
use ruvi_harness_sandbox::bounded_line::{BoundedLine, read_bounded_line};
use serde_json::Value;

use super::mcp::{MAX_LINE_LEN, ToolAnswer, answer_in, call_line};

/// A tool's open program.
#[derive(Debug)]
pub struct Session {
    talk: Mutex<Talk>,
    run: LongRun,
}

#[derive(Debug)]
struct Talk {
    pipes: Option<(ChildStdin, BufReader<ChildStdout>)>,
    calls: u64,
}

impl Session {
    /// Speaks to `run`.
    #[must_use]
    pub fn new(run: LongRun) -> Self {
        let pipes = run.take_pipes();
        let pipes = pipes.map(|(stdin, stdout)| (stdin, BufReader::new(stdout)));
        Self {
            talk: Mutex::new(Talk { pipes, calls: 0 }),
            run,
        }
    }

    /// Whether the program is there no more.
    #[must_use]
    pub fn is_ended(&self) -> bool {
        self.run.is_ended()
    }

    /// Calls `tool`, which may take `limit`, and then leaves the program open
    /// for `idle`. A program that fails to answer is ended: whatever it says
    /// later would pass for the answer to another call.
    ///
    /// # Errors
    /// Why there is no answer.
    pub fn call(
        &self,
        tool: &str,
        arguments: &Value,
        limit: Duration,
        idle: Duration,
    ) -> Result<ToolAnswer, String> {
        let mut talk = self.talk.lock().unwrap_or_else(PoisonError::into_inner);
        // Its end frees a write or a read that waits for the program.
        let until = Instant::now() + limit;
        if !self.run.ends_at(until) {
            return Err("it was closed".to_owned());
        }
        let answer = talk.ask(tool, arguments).map_err(|why| {
            if Instant::now() >= until {
                format!("it took more than {} s", limit.as_secs())
            } else {
                why
            }
        });
        if answer.is_err() || !self.run.ends_at(Instant::now() + idle) {
            self.run.end();
        }
        answer
    }
}

impl Talk {
    fn ask(&mut self, tool: &str, arguments: &Value) -> Result<ToolAnswer, String> {
        const GONE: &str = "its program ended";
        self.calls += 1;
        let (stdin, stdout) = self.pipes.as_mut().ok_or(GONE)?;
        let line = call_line(self.calls, tool, arguments);
        stdin.write_all(line.as_bytes()).map_err(|_| GONE)?;
        loop {
            match read_bounded_line(stdout, MAX_LINE_LEN) {
                Ok(BoundedLine::Line(line)) => {
                    if let Some(answer) = answer_in(&line, self.calls)? {
                        return Ok(answer);
                    }
                }
                Ok(BoundedLine::TooLong) => return Err("its answer is too long".to_owned()),
                Ok(BoundedLine::Eof) => return Err(GONE.to_owned()),
                Err(_) => return Err("its answer can't be read".to_owned()),
            }
        }
    }
}
