//! `ruvi-harness`: thin external Ruvi plugin for the zero-trust AI harness
//! ecosystem (Ruvi ADRs 0008, 0013, and 0015).
//!
//! Speaks Ruvi's Plugin API v1 over `Content-Length`-framed JSON-RPC on
//! stdin/stdout, bridges `:Harness` worktree commands to `ruvi-harnessd`, and
//! exposes the `sandbox-exec` trampoline from `ruvi-harness-sandbox`.

#[cfg(unix)]
mod agents_map;
#[cfg(unix)]
mod agents_map_cards;
#[cfg(unix)]
mod chat;
#[cfg(unix)]
mod chat_feed;
mod chat_marks;
#[cfg(unix)]
mod chat_output;
#[cfg(unix)]
mod chat_turn;
pub mod commands;
pub mod complete;
pub mod confirm;
mod diagnostics;
mod framing;
#[cfg(unix)]
mod home;
mod home_facts;
mod home_logo;
mod home_mark;
mod host;
mod mode;
#[cfg(unix)]
mod outcome;
pub mod plugin;
pub mod protocol;
pub mod protocol_home;
#[cfg(unix)]
mod review;
mod review_mutants;
mod review_proofs;
#[cfg(unix)]
mod worktrees_view;

pub use ruvi_harness_sandbox as sandbox;
pub use ruvi_harnessd::{config, git, worktrees};
