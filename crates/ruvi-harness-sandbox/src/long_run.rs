//! A program that stays open and is spoken to over its pipes, until its time
//! is over or someone stops it.

use std::io;
use std::process::{ChildStdin, ChildStdout};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crate::run_stop::{PipesClosed, RunStop};
use crate::running::{Launch, Output, Pipes, Running};

/// Says in [`PipesClosed`] that the program ends now.
const ENDS: u8 = 1;

/// A program that stays open. Dropping this ends it, and waits until it and
/// what was kept for it are gone.
#[derive(Debug)]
pub struct LongRun {
    clock: Arc<Clock>,
    pipes: Mutex<Option<(ChildStdin, ChildStdout)>>,
    watch: Option<JoinHandle<()>>,
}

/// When the program ends.
#[derive(Debug)]
struct Clock {
    ended: Arc<PipesClosed>,
    ends_at: Mutex<Instant>,
    stops: Vec<RunStop>,
}

impl LongRun {
    /// Starts `program`. It ends at the moment of `ends`, unless
    /// [`Self::ends_at`] moves it, or with the first of its stops. `kept` is
    /// dropped once the program is gone.
    ///
    /// # Errors
    /// It can't start.
    pub fn start(
        program: &mut impl Launch,
        (ends_at, stops): (Instant, &[RunStop]),
        kept: impl Send + 'static,
    ) -> io::Result<Self> {
        let mut running = program.launch(Pipes {
            stdin: true,
            stdout: Output::Pipe,
            stderr: Output::Discard,
        })?;
        let pipes = running.stdin.take().zip(running.stdout.take());
        let clock = Arc::new(Clock {
            ended: Arc::new((Mutex::new(0), Condvar::new())),
            ends_at: Mutex::new(ends_at),
            stops: stops.to_vec(),
        });
        for stop in stops {
            stop.watch(&clock.ended);
        }
        let of_watch = Arc::clone(&clock);
        let watch = thread::spawn(move || {
            of_watch.wait();
            end(running);
            drop(kept);
        });
        Ok(Self {
            clock,
            pipes: Mutex::new(pipes),
            watch: Some(watch),
        })
    }

    /// Its input and output, for the first who asks.
    pub fn take_pipes(&self) -> Option<(ChildStdin, ChildStdout)> {
        let mut pipes = self.pipes.lock().unwrap_or_else(PoisonError::into_inner);
        pipes.take()
    }

    /// Moves its end. `false` when it already ended, or is ending.
    #[must_use]
    pub fn ends_at(&self, moment: Instant) -> bool {
        self.clock.set(moment)
    }

    /// Ends it now, without waiting for it to be gone.
    pub fn end(&self) {
        self.clock.end();
    }

    /// Whether it ended, or is ending.
    #[must_use]
    pub fn is_ended(&self) -> bool {
        self.clock.is_over(*self.clock.lock())
    }
}

impl Drop for LongRun {
    fn drop(&mut self) {
        self.end();
        if let Some(watch) = self.watch.take() {
            let _ = watch.join();
        }
    }
}

impl Clock {
    fn lock(&self) -> std::sync::MutexGuard<'_, u8> {
        self.ended.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the program must end, given what [`PipesClosed`] says. The
    /// watcher may not know it yet, and nobody may use the program by then.
    fn is_over(&self, ended: u8) -> bool {
        let ends_at = *self.ends_at.lock().unwrap_or_else(PoisonError::into_inner);
        ended == ENDS || Instant::now() >= ends_at || self.stops.iter().any(RunStop::is_stopped)
    }

    fn set(&self, moment: Instant) -> bool {
        // Under the watcher's lock, so it never ends a program that was just
        // given more time.
        let ended = self.lock();
        if self.is_over(*ended) {
            return false;
        }
        *self.ends_at.lock().unwrap_or_else(PoisonError::into_inner) = moment;
        self.ended.1.notify_all();
        true
    }

    fn end(&self) {
        *self.lock() = ENDS;
        self.ended.1.notify_all();
    }

    /// Returns when the program must end, and says so.
    fn wait(&self) {
        let mut ended = self.lock();
        while !self.is_over(*ended) {
            let ends_at = *self.ends_at.lock().unwrap_or_else(PoisonError::into_inner);
            let left = ends_at.saturating_duration_since(Instant::now());
            let waited = self.ended.1.wait_timeout(ended, left);
            ended = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
        *ended = ENDS;
    }
}

fn end(mut running: Running) {
    let _ = running.kill();
    let _ = running.wait();
}

#[cfg(all(test, unix))]
#[path = "long_run_tests.rs"]
mod tests;
