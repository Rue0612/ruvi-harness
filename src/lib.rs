//! `ruvi-harness`: the agent harness plugin for the Ruvi editor (Ruvi
//! decision 0008). It owns one git worktree and branch per AI agent, makes
//! the agents' checkpoint commits, and runs agents in a Landlock sandbox
//! that may write only their own worktree.

pub mod commands;
pub mod config;
mod framing;
pub mod git;
mod host;
pub mod plugin;
pub mod protocol;
pub mod sandbox;
pub mod worktrees;
