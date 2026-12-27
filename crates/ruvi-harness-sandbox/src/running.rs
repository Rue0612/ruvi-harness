//! A program that runs in a sandbox: its pipes and its end.

use std::fs::File;
use std::io;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};

use crate::spawner::spawn_on_spawner_thread;

/// What the standard streams of a program are.
#[derive(Debug)]
pub struct Pipes {
    /// Whether its input is a pipe, and not empty.
    pub stdin: bool,
    /// Its output.
    pub stdout: Output,
    /// Its errors.
    pub stderr: Output,
}

/// Where a program writes.
#[derive(Debug)]
pub enum Output {
    /// Nowhere.
    Discard,
    /// To whoever started it.
    Pipe,
    /// To an open file.
    File(File),
}

impl From<Output> for Stdio {
    fn from(output: Output) -> Self {
        match output {
            Output::Discard => Self::null(),
            Output::Pipe => Self::piped(),
            Output::File(file) => file.into(),
        }
    }
}

/// Something that starts a program: a [`Sandbox`](crate::Sandbox). A plain
/// [`Command`] is one too, so a test can put its own program in that place.
pub trait Launch {
    /// Starts it.
    ///
    /// # Errors
    /// It can't start.
    fn launch(&mut self, pipes: Pipes) -> io::Result<Running>;
}

impl Launch for Command {
    fn launch(&mut self, pipes: Pipes) -> io::Result<Running> {
        let stdin = if pipes.stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        };
        self.stdin(stdin).stdout(pipes.stdout).stderr(pipes.stderr);
        let mut child = spawn_on_spawner_thread(self)?;
        Ok(Running {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            child,
        })
    }
}

/// A started program. Dropping this ends it, with all it started in its
/// sandbox, and so does the end of this process.
#[derive(Debug)]
pub struct Running {
    /// Its input, when that is a pipe.
    pub stdin: Option<ChildStdin>,
    /// Its output, when that is a pipe.
    pub stdout: Option<ChildStdout>,
    /// Its errors, when that is a pipe.
    pub stderr: Option<ChildStderr>,
    child: Child,
}

impl Running {
    /// How it ended, if it did.
    ///
    /// # Errors
    /// The system can't tell.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// Closes its input and waits for its end.
    ///
    /// # Errors
    /// The system can't tell.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        drop(self.stdin.take());
        self.child.wait()
    }

    /// Ends it now. Nothing happens if it already ended.
    ///
    /// # Errors
    /// The system refuses.
    pub fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.kill();
        let _ = self.wait();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Read;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    const LONG: &str = "600";
    const SOON: Duration = Duration::from_secs(10);

    fn sleeper() -> Running {
        let pipes = Pipes {
            stdin: false,
            stdout: Output::Pipe,
            stderr: Output::Discard,
        };
        Command::new("sleep").arg(LONG).launch(pipes).unwrap()
    }

    #[test]
    fn dropping_it_ends_the_program() {
        let mut running = sleeper();
        let mut output = running.stdout.take().unwrap();
        let started = Instant::now();
        drop(running);
        output.read_to_end(&mut Vec::new()).unwrap();
        assert!(started.elapsed() < SOON);
    }

    #[test]
    fn it_outlives_the_thread_that_started_it() {
        let mut running = thread::spawn(sleeper).join().unwrap();
        assert!(running.try_wait().unwrap().is_none());
    }
}
