//! Zone A launch: the `bwrap` command an agent or driver runs in.
//!
//! The caller owns the process (the daemon speaks JSON-RPC over its stdio), so
//! this hands back a ready [`Command`] plus the [`StubGuard`] that must live
//! until the process exits.

use std::ffi::{OsStr, OsString};
use std::process::Command;
use std::time::Duration;

use crate::bwrap::{RunOutcome, SandboxError, StubGuard, ZoneASpec, ZoneLauncher};

impl ZoneLauncher {
    /// Builds the `bwrap --unshare-all` command for `program` in Zone A. The
    /// trampoline inside relays the agent's `proxy.sock` on a loopback port
    /// and exports it as `HTTP_PROXY`/`HTTPS_PROXY`. Keep the guard alive until
    /// the process exits; dropping it removes the mount stubs.
    #[cfg(target_os = "linux")]
    pub fn zone_a_command(
        &self,
        spec: &ZoneASpec<'_>,
        program: &OsStr,
        args: &[OsString],
    ) -> Result<(Command, StubGuard), SandboxError> {
        let bubblewrap = self
            .bubblewrap
            .as_ref()
            .ok_or(SandboxError::BubblewrapMissing)?;
        let empty_ro_dir = crate::bwrap_exec::create_empty_guard_dir(spec.tmp_dir)?;
        let built = self.build_zone_a_args(spec, &empty_ro_dir, program, args);
        let (bwrap_args, mut guard) = match built {
            Ok(pair) => pair,
            Err(err) => {
                let _ = std::fs::remove_dir(&empty_ro_dir);
                return Err(err);
            }
        };
        guard.own_empty_ro_dir(empty_ro_dir);
        let mut command = bubblewrap.command();
        command.args(bwrap_args);
        Ok((command, guard))
    }

    /// Fail-closed on non-Linux hosts until platform parity exists (ADR 0006).
    #[cfg(not(target_os = "linux"))]
    pub fn zone_a_command(
        &self,
        _spec: &ZoneASpec<'_>,
        _program: &OsStr,
        _args: &[OsString],
    ) -> Result<(Command, StubGuard), SandboxError> {
        Err(SandboxError::UnsupportedPlatform)
    }

    /// Runs `program` in Zone A until it ends or `timeout` passes, for a step
    /// that isn't a conversation, such as a check of the agent's login.
    #[cfg(target_os = "linux")]
    pub fn run_zone_a(
        &self,
        spec: &ZoneASpec<'_>,
        program: &OsStr,
        args: &[OsString],
        timeout: Duration,
    ) -> Result<RunOutcome, SandboxError> {
        use std::process::Stdio;
        let (mut command, guard) = self.zone_a_command(spec, program, args)?;
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let stop = crate::RunStop::default();
        let outcome = crate::bwrap_exec::wait_with_timeout(command, timeout, None, &stop)?;
        drop(guard);
        Ok(outcome)
    }

    /// Fail-closed on non-Linux hosts until platform parity exists (ADR 0006).
    #[cfg(not(target_os = "linux"))]
    pub fn run_zone_a(
        &self,
        _spec: &ZoneASpec<'_>,
        _program: &OsStr,
        _args: &[OsString],
        _timeout: Duration,
    ) -> Result<RunOutcome, SandboxError> {
        Err(SandboxError::UnsupportedPlatform)
    }
}
