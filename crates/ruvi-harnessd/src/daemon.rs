//! The daemon's process: takes the data, serves its clients and leaves
//! cleanly (decision `0074`).

use std::ffi::OsString;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use crate::clients::{self, Clients};
use crate::daemon_lock::DaemonLock;
use crate::lifetime::UNUSED_GRACE;
use crate::service_dirs::ServiceDirs;
use crate::services::tell_work;
use crate::shared::SharedDir;
use crate::supervisor::Supervisor;
use crate::trusted_config::load_trusted_config;

/// How often chats and teams not used for `saved_chats_days` are looked for.
const TIDY_EVERY: Duration = Duration::from_secs(60 * 60);

/// What the daemon starts with.
#[derive(Debug)]
pub struct Options {
    /// Its folders and the user's config.
    pub dirs: ServiceDirs,
    /// The socket of Ruvi's service, which lets the clients in
    /// (decision `0082`).
    pub services: Option<OsString>,
    /// Ends once no Ruvi is open and nothing is at work.
    pub exit_when_unused: bool,
}

/// Serves requests until the daemon has to leave.
///
/// # Errors
/// Why it can't start, for the user.
pub fn serve(options: Options) -> Result<(), String> {
    let Options {
        dirs:
            ServiceDirs {
                data: data_dir,
                shared,
                config,
            },
        services,
        exit_when_unused,
    } = options;
    // Fail closed: this file is trusted policy, so a malformed one must
    // never silently become default policy.
    let trusted =
        load_trusted_config(&config).map_err(|err| format!("{err} (in {})", config.display()))?;
    let socket = services.as_deref().map(PathBuf::from);
    let services = clients::connect(services.as_deref())?;
    // Held until the process ends, so nothing of this daemon still writes
    // when the next one reads.
    let lock = DaemonLock::take(&data_dir).map_err(|err| err.to_string())?;
    let clients = Clients::take(services)?;
    let supervisor = Supervisor::with_shared(data_dir, SharedDir::new(&shared), trusted)
        .with_config_file(config);
    // Before any client is answered: only now this daemon has the data.
    supervisor.bring_teams_back();
    let telling = supervisor.clone();
    thread::spawn(move || telling.keep_telling());
    let tidying = supervisor.clone();
    thread::spawn(move || {
        loop {
            tidying.tidy_chats();
            tidying.tidy_teams();
            tidying.tidy_code_maps();
            thread::sleep(TIDY_EVERY);
        }
    });
    if let Some(socket) = socket {
        let life = supervisor.life.clone();
        thread::spawn(move || tell_work(&socket, &life));
    }
    let close = clients.serve(&supervisor);
    let why = supervisor.wait_for_end(exit_when_unused, UNUSED_GRACE);
    supervisor.leave(why);
    close();
    // The process ends here with threads that still hold what they use, so
    // the kernel gives the lock back, never this function.
    std::mem::forget(lock);
    Ok(())
}
