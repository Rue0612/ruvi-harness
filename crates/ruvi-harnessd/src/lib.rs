//! `ruvi-harnessd`: user-level zero-trust supervisor daemon (Zone B, Trusted
//! Computing Base — Ruvi ADR 0015).
//!
//! Owns Git worktrees ([`worktrees`]), safe hook-free Git execution ([`git`]),
//! harness configuration ([`config`]), the `0700` + `SO_PEERCRED` local Unix
//! socket boundary ([`socket`]), and the supervisor state/quotas foundation
//! ([`supervisor`]), backed by [`collective`] and [`ruvi_harness_sandbox`].

pub mod config;
pub mod git;
#[cfg(unix)]
pub mod socket;
pub mod supervisor;
pub mod worktrees;
