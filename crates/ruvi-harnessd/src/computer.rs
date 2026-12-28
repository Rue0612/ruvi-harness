//! The computer's own programs that the daemon runs itself, outside a sandbox:
//! Git and `date`. Every other program is for a sandbox to run
//! ([`ruvi_harness_sandbox::Sandboxes`]).

use std::io;
use std::process::Command;

use ruvi_harness_sandbox::find_executable;

const PATH_ENV: &str = "PATH";

/// A command for `name`, from an absolute directory of the daemon's own
/// `PATH`: never from an agent's, or from an entry that depends on the
/// directory the daemon is in.
///
/// # Errors
/// `NotFound` when no such directory has it.
pub(crate) fn program(name: &str) -> io::Result<Command> {
    let path_var = std::env::var_os(PATH_ENV);
    let found = find_executable(name, path_var.as_deref()).ok_or_else(|| {
        let missing = format!("no `{name}` in the absolute directories of PATH");
        io::Error::new(io::ErrorKind::NotFound, missing)
    })?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the computer's own programs, which need no sandbox"
    )]
    Ok(Command::new(found))
}
