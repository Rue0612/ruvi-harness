//! What a service tells the others from time to time on [`Supervisor`]
//! (decision `0081`). What they tell is read whenever it is needed.

use std::thread;
#[cfg(target_os = "linux")]
use std::time::Duration;

use crate::disk::{DiskBreakdown, MeasuredDisk, scan_workspace_dirs};
#[cfg(target_os = "linux")]
use crate::lifetime::Kind;
use crate::shared::say;
use crate::supervisor::Supervisor;
use crate::supervisor_proofs::PROOFS_DIR;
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
        let measured = self.measure_disk();
        if let Err(err) = self
            .quotas
            .disk()
            .tell_measured(measured.generation, measured.breakdown.total_bytes)
        {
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

    /// Measures the files of the agents here, coalescing with any scan already
    /// in flight.
    pub(crate) fn measure_disk(&self) -> MeasuredDisk {
        self.quotas.disk().measure(|| self.own_disk_breakdown())
    }

    /// Like [`Self::measure_disk`], ensuring the scan started after
    /// `after_gen`.
    pub(crate) fn measure_disk_after(&self, after_gen: u64) -> MeasuredDisk {
        self.quotas
            .disk()
            .measure_after(after_gen, || self.own_disk_breakdown())
    }

    /// Single-pass total and per-worktree bytes of the agents' files here.
    pub(crate) fn own_disk_breakdown(&self) -> DiskBreakdown {
        let data_dir = self.collective.data_dir();
        scan_workspace_dirs(
            &data_dir.join(WORKTREES_DIR),
            &data_dir.join(AGENTS_DIR),
            &data_dir.join(GIT_DIR),
            PROOFS_DIR,
        )
    }
}
