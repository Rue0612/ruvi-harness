//! What a service tells the others from time to time on [`Supervisor`]
//! (decision `0081`). What they tell is read whenever it is needed.

use std::thread;
#[cfg(target_os = "linux")]
use std::time::Duration;

use crate::disk::bytes_in;
#[cfg(target_os = "linux")]
use crate::lifetime::Kind;
use crate::shared::say;
use crate::supervisor::Supervisor;
use crate::{
    agents::AGENTS_DIR,
    worktrees::{WORKTREES_DIR, own::GIT_DIR},
};

/// How often the files of agents at work are measured.
#[cfg(target_os = "linux")]
const TELL_EVERY: Duration = Duration::from_secs(60);

impl Supervisor {
    /// Tells the others about the files here: now, each minute while agents
    /// are open or a review builds, and once after that.
    #[cfg(target_os = "linux")]
    pub(crate) fn keep_telling(&self) {
        let mut tells = true;
        loop {
            let works = !self.agents.list().is_empty()
                || self.goals.open() > 0
                || self.life.runs(Kind::Proof);
            if works || tells || self.quotas.owes() {
                self.tell_disk();
                self.quotas.keep_spend();
            }
            tells = works;
            thread::sleep(TELL_EVERY);
        }
    }

    /// Tells the services of other projects how much the files here take.
    pub(crate) fn tell_disk(&self) {
        let disk = self.quotas.disk();
        let _one = disk.measuring();
        if let Err(err) = disk.tell(self.own_disk()) {
            say(format_args!(
                "other projects don't hear of the disk used here: {err}"
            ));
        }
    }

    /// Does [`Self::tell_disk`] apart: to measure may take a moment.
    pub(crate) fn tell_disk_later(&self) {
        let supervisor = self.clone();
        thread::spawn(move || supervisor.tell_disk());
    }

    /// Bytes that the files of the agents here take.
    pub(crate) fn own_disk(&self) -> u64 {
        let data_dir = self.collective.data_dir();
        let dirs = [WORKTREES_DIR, AGENTS_DIR, GIT_DIR].map(|dir| data_dir.join(dir));
        bytes_in(dirs.to_vec())
    }
}
