//! Starts every sandbox from one long-lived thread.
//!
//! Sandboxes run under `bwrap --die-with-parent`, which sets
//! `PR_SET_PDEATHSIG`. Linux sends that signal when the *thread* that forked
//! the child exits, not when the whole process does (`prctl(2)`). The daemon
//! serves each client connection on its own thread, so an agent forked there
//! was killed as soon as the `agent/start` connection closed, and the next
//! prompt wrote to a dead pipe. Forking from this thread, which lives as
//! long as the daemon, keeps them alive between requests while they still die
//! with the daemon.

use std::io;
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use std::thread;

/// Name of the thread that forks every sandbox.
const SPAWNER_THREAD_NAME: &str = "ruvi-harnessd-spawner";
/// Program of the inert command left in a caller's slot while its command is
/// lent to the spawner thread. It is never run.
const LENT_COMMAND_PLACEHOLDER: &str = "ruvi-harnessd-lent-command";

/// The command to fork and where to send it back with the spawn result.
type SpawnJob = (Command, Sender<(Command, io::Result<Child>)>);

static SPAWNER: OnceLock<io::Result<Sender<SpawnJob>>> = OnceLock::new();

/// Forks `command` from the long-lived spawner thread and returns the child.
///
/// `command` is lent to that thread for the call and handed back unchanged,
/// so callers keep owning it as with [`Command::spawn`].
///
/// # Errors
///
/// The spawn error, or an error when the spawner thread cannot be started or
/// has stopped.
pub(crate) fn spawn_on_spawner_thread(command: &mut Command) -> io::Result<Child> {
    let jobs = SPAWNER
        .get_or_init(start_spawner_thread)
        .as_ref()
        .map_err(|err| io::Error::new(err.kind(), err.to_string()))?;
    #[expect(
        clippy::disallowed_methods,
        reason = "only a placeholder: it never starts"
    )]
    let lent = std::mem::replace(command, Command::new(LENT_COMMAND_PLACEHOLDER));
    let (reply_tx, reply_rx) = mpsc::channel();
    jobs.send((lent, reply_tx)).map_err(|_| spawner_stopped())?;
    let (returned, result) = reply_rx.recv().map_err(|_| spawner_stopped())?;
    *command = returned;
    result
}

fn start_spawner_thread() -> io::Result<Sender<SpawnJob>> {
    let (jobs_tx, jobs_rx) = mpsc::channel::<SpawnJob>();
    thread::Builder::new()
        .name(SPAWNER_THREAD_NAME.to_owned())
        .spawn(move || {
            // `jobs_tx` lives in a static, so this loop runs until the daemon
            // exits and the thread never ends while sandboxes depend on it.
            for (mut command, reply) in jobs_rx {
                let result = command.spawn();
                let _ = reply.send((command, result));
            }
        })?;
    Ok(jobs_tx)
}

fn spawner_stopped() -> io::Error {
    io::Error::other("the spawner thread has stopped")
}
