//! Runs a sandbox to its end and keeps what it wrote.

use std::io::Read;
use std::process::Output as Ran;

use ruvi_harness_sandbox::{Launch, Output, Pipes, Sandbox};

/// Starts `sandbox` without input, for programs that write little.
pub fn to_the_end(mut sandbox: Sandbox) -> Ran {
    let mut running = sandbox
        .launch(Pipes {
            stdin: false,
            stdout: Output::Pipe,
            stderr: Output::Pipe,
        })
        .unwrap();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let (mut out, mut err) = (running.stdout.take(), running.stderr.take());
    out.as_mut().unwrap().read_to_end(&mut stdout).unwrap();
    err.as_mut().unwrap().read_to_end(&mut stderr).unwrap();
    Ran {
        status: running.wait().unwrap(),
        stdout,
        stderr,
    }
}
