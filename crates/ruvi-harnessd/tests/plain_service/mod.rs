//! A test in the place of Ruvi's service. It confines nothing: what is tested
//! is what the harness asks for, and what it does with the answers.

use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ruvi_plugin_sdk::services::{
    Lines, SandboxAnswer, SandboxRequest, ServiceRequest, Wait, send_line,
};

/// What the end of a program by a signal adds to the signal's number.
pub const SIGNAL_EXIT_BASE: i32 = 128;
const POLL: Duration = Duration::from_millis(5);

/// What runs for a request, or why nothing does.
pub type Decided = Result<Command, &'static str>;

/// Answers every request that comes to `listener` with what `decide` says.
pub fn serve(
    listener: UnixListener,
    decide: impl Fn(&SandboxRequest) -> Decided + Send + Sync + 'static,
) {
    let decide = Arc::new(decide);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let decide = Arc::clone(&decide);
            thread::spawn(move || answer(stream.unwrap(), decide.as_ref()));
        }
    });
}

fn answer(stream: UnixStream, decide: &dyn Fn(&SandboxRequest) -> Decided) {
    let mut lines = Lines::new(stream);
    let line = lines.next(Wait::Forever).unwrap().unwrap();
    let ServiceRequest::Run(request) = serde_json::from_slice(&line.text).unwrap() else {
        panic!("only sandboxes are asked for");
    };
    let say = |lines: &Lines, answer| {
        let _ = send_line(lines.stream(), &answer, &[]);
    };
    let mut command = match decide(&request) {
        Ok(command) => command,
        Err(reason) => {
            let reason = reason.to_owned();
            say(&lines, SandboxAnswer::Refused { reason });
            return;
        }
    };
    streams(&mut command, &request, line.descriptors);
    let mut child = command
        .spawn()
        .unwrap_or_else(|err| panic!("{}: {err}", request.program));
    // The program's ends of its streams are in it.
    drop(command);
    say(&lines, SandboxAnswer::Started {});
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        let open = matches!(lines.next(Wait::Now), Err(err) if err.kind() == ErrorKind::WouldBlock);
        if !open {
            let _ = child.kill();
        }
        thread::sleep(POLL);
    };
    let signal = status.signal().map(|signal| SIGNAL_EXIT_BASE + signal);
    let code = status.code().or(signal).unwrap();
    say(&lines, SandboxAnswer::Ended { code });
}

/// The program of `request`, with nothing around it.
pub fn plain(request: &SandboxRequest) -> Command {
    let mut command = Command::new(&request.program);
    command
        .args(&request.args)
        .env_clear()
        .envs(&request.env)
        .current_dir(&request.working_dir);
    command
}

fn streams(command: &mut Command, request: &SandboxRequest, files: Vec<OwnedFd>) {
    let mut files = files.into_iter();
    let mut stream = |there: bool| {
        if there {
            Stdio::from(files.next().unwrap())
        } else {
            Stdio::null()
        }
    };
    command
        .stdin(stream(request.stdin))
        .stdout(stream(request.stdout))
        .stderr(stream(request.stderr));
}
