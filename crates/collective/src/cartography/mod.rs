//! Zero-token code cartography (Wave 1.1, `docs/cartography-design.md`).
//!
//! Pure data and functions: no I/O, no git, no parser. Parsing runs in a
//! confined helper process and git reads in the daemon; both hand this module
//! plain values, so the crate stays standalone (`AGENTS.md` rule 4).
//!
//! - [`ast1`]: the `sha256-ast1` symbol content hash over a parser-neutral
//!   token stream (design §4).
//! - [`symbol`]: harness symbol kinds, per-file symbol lists validated as
//!   untrusted helper output, and `symbol` memory anchors that refuse
//!   ambiguous identities (design §4, `docs/memory-design.md` §5).

pub mod ast1;
pub mod symbol;

#[cfg(test)]
mod ast1_tests;
#[cfg(test)]
mod symbol_tests;
