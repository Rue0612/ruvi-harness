//! `collective`: editor-agnostic bio-temporal AST memory, portable
//! [`capsule::TaskCapsule`] persistence, 0-token code cartography, and MCP
//! server foundation (Ruvi ADR 0016 & ADR 0017).
//!
//! By design this crate has **zero** dependency on `ruvi`, `ruvi-harnessd`,
//! `ruvi-harness-sandbox`, or any LLM SDK, accepts a configurable data
//! directory (`--data-dir`), and compiles/tests standalone so it can be
//! extracted into its own repository once `v1`/`v2` formats stabilize.

#![cfg_attr(not(test), warn(clippy::disallowed_methods))]

pub mod capsule;
pub mod cartography;
pub mod compact;
pub mod diagnostics;
pub mod mcp;
pub mod memory;
pub mod plan;
pub mod private_fs;
pub mod roadmap;
pub mod stats;
pub mod store;
pub mod surgical;
pub mod team;
pub mod verify;
