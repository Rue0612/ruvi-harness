//! `ruvi-harnessd`: user-level zero-trust supervisor daemon (Zone B, Trusted
//! Computing Base — Ruvi ADR 0015).
//!
//! Owns Git worktrees ([`worktrees`]), safe hook-free Git execution ([`git`]),
//! harness configuration ([`config`]), global cross-project quotas
//! ([`quotas`]), the many-to-many `Task <-> Repository` registry
//! ([`registry`]), the `0700` + `SO_PEERCRED` local Unix socket boundary
//! ([`socket`]), and the supervisor dispatcher ([`supervisor`]), backed by
//! [`collective`] and [`ruvi_harness_sandbox`].

pub mod config;
pub mod git;
pub mod quotas;
pub mod registry;
#[cfg(unix)]
pub mod socket;
pub mod supervisor;
pub mod worktrees;
