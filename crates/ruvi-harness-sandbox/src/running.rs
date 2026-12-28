//! A program that runs in a sandbox: its pipes and its end.

use std::fs::File;
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::OwnedFd;
#[cfg(target_os = "linux")]
use std::os::unix::process::ExitStatusExt;
#[cfg(target_os = "linux")]
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};

#[cfg(target_os = "linux")]
use ruvi_plugin_sdk::services::{Files, Sandbox, SandboxRequest, StartError, WaitError};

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

#[cfg(target_os = "linux")]
impl Output {
    /// The program's end of it, and this process's.
    fn ends(self) -> io::Result<(Option<OwnedFd>, Option<OwnedFd>)> {
        Ok(match self {
            Self::Discard => (None, None),
            Self::Pipe => {
                let (reader, writer) = io::pipe()?;
                (Some(writer.into()), Some(reader.into()))
            }
            Self::File(file) => (Some(file.into()), None),
        })
    }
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
        let mut child = self.spawn()?;
        Ok(Running {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            program: Program::Child(child),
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
    program: Program,
}

/// What a [`Running`] stands for.
#[derive(Debug)]
enum Program {
    /// A process of this one, in a test.
    Child(Child),
    /// A sandbox that Ruvi's service made.
    #[cfg(target_os = "linux")]
    Asked(Sandbox),
}

/// How the program of a sandbox ended with `code`. A signal that ended it is
/// 128 plus its number there. No program ends with a code that needs more than
/// a byte, and cut to one it could look like success.
#[cfg(target_os = "linux")]
fn status_of(code: i32) -> io::Result<ExitStatus> {
    /// Where the exit code is in what the system says of an end.
    const CODE_SHIFT: i32 = 8;
    let code = u8::try_from(code)
        .map_err(|_| io::Error::other(format!("Ruvi's service gave no exit code: {code}")))?;
    Ok(ExitStatus::from_raw(i32::from(code) << CODE_SHIFT))
}

/// Why there is no exit code. The reason can hold text of whoever chose the
/// program, so no control character stays in it.
#[cfg(target_os = "linux")]
fn no_end(err: WaitError) -> io::Error {
    match err {
        WaitError::Io(err) => err,
        not_started @ WaitError::NotStarted(_) => {
            let text = not_started.to_string();
            io::Error::other(text.replace(|c: char| c.is_control(), " "))
        }
    }
}

impl Running {
    /// Asks Ruvi's service at `socket` for the sandbox of `request`.
    ///
    /// # Errors
    /// The service refuses it, or can't be asked.
    #[cfg(target_os = "linux")]
    pub(crate) fn ask(socket: &Path, request: SandboxRequest, pipes: Pipes) -> io::Result<Self> {
        let (theirs, stdin) = if pipes.stdin {
            let (reader, writer) = io::pipe()?;
            (Some(OwnedFd::from(reader)), Some(OwnedFd::from(writer)))
        } else {
            (None, None)
        };
        let (their_stdout, stdout) = pipes.stdout.ends()?;
        let (their_stderr, stderr) = pipes.stderr.ends()?;
        let files = Files {
            stdin: theirs,
            stdout: their_stdout,
            stderr: their_stderr,
        };
        let sandbox = Sandbox::start(socket, request, &files).map_err(|err| match err {
            StartError::Io(err) => err,
            refused @ StartError::Refused(_) => io::Error::other(refused),
        })?;
        Ok(Self {
            stdin: stdin.map(ChildStdin::from),
            stdout: stdout.map(ChildStdout::from),
            stderr: stderr.map(ChildStderr::from),
            program: Program::Asked(sandbox),
        })
    }

    /// How it ended, if it did.
    ///
    /// # Errors
    /// The program never started, or the system can't tell.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match &mut self.program {
            Program::Child(child) => child.try_wait(),
            #[cfg(target_os = "linux")]
            Program::Asked(sandbox) => {
                let code = sandbox.try_wait().map_err(no_end)?;
                code.map(status_of).transpose()
            }
        }
    }

    /// Closes its input and waits for its end.
    ///
    /// # Errors
    /// The program never started, or the system can't tell.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        drop(self.stdin.take());
        match &mut self.program {
            Program::Child(child) => child.wait(),
            #[cfg(target_os = "linux")]
            Program::Asked(sandbox) => sandbox.wait().map_err(no_end).and_then(status_of),
        }
    }

    /// Ends it now. Nothing happens if it already ended.
    ///
    /// # Errors
    /// The system refuses.
    pub fn kill(&mut self) -> io::Result<()> {
        match &mut self.program {
            Program::Child(child) => child.kill(),
            // Closed already when it ended.
            #[cfg(target_os = "linux")]
            Program::Asked(sandbox) => match sandbox.kill() {
                Err(err) if err.kind() == io::ErrorKind::NotConnected => Ok(()),
                killed => killed,
            },
        }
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

    /// Why: cut to a byte, 256 would read as success.
    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_real_exit_code_is_an_end() {
        assert!(status_of(0).unwrap().success());
        assert_eq!(status_of(255).unwrap().code(), Some(255));
        for code in [-1, 256, i32::MIN, i32::MAX] {
            assert!(status_of(code).is_err(), "{code}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_reason_can_not_control_a_terminal() {
        let err = no_end(WaitError::NotStarted("no \u{1b}[2Jprogram\n".to_owned()));
        assert_eq!(
            err.to_string(),
            "the program did not start: no  [2Jprogram "
        );
    }

    #[test]
    fn it_outlives_the_thread_that_started_it() {
        let mut running = thread::spawn(sleeper).join().unwrap();
        assert!(running.try_wait().unwrap().is_none());
    }
}
