//! Zero-token code cartography (Wave 1.1, `docs/cartography-design.md`).
//!
//! Pure data and functions: no I/O, no git, no parser. Parsing runs in a
//! confined helper process and git reads in the daemon; both hand this module
//! plain values, so the crate stays standalone (`AGENTS.md` rule 4).
//!
//! - [`ambient`]: names that reach processes, the network, files or the
//!   environment.
//! - [`arch_diff`]: what changed between the graphs of two trees.
//! - [`ast1`]: the `sha256-ast1` symbol content hash over a parser-neutral
//!   token stream (design §4).
//! - [`blast`]: blast radius, reverse reachability bounded by depth.
//! - [`contracts`]: whether code keeps the contracts of a team's plan.
//! - [`graph`]: the symbol graph of a tree, references resolved by name.
//! - [`join_check`]: pure `sha256-ast1` symbol verification for 3-way joins.
//! - [`names`]: qualname segments, the crate and module a path implies, and
//!   reference paths reduced to matchable keys.
//! - [`places`]: where each part of a program is on its map.
//! - [`reach`]: what a set of symbols may call, forward reachability.
//! - [`refs`]: the raw, unresolved names each symbol uses and the file's
//!   `use` imports, validated as untrusted helper output (design §4, Graph).
//! - [`symbol`]: harness symbol kinds, per-file symbol lists validated as
//!   untrusted helper output, and `symbol` memory anchors that refuse
//!   ambiguous identities (design §4, `docs/memory-design.md` §5).
//! - [`wire`]: the length-prefixed frames between the daemon and the parser
//!   helper (design §1), shared so both ends agree on one definition.

pub mod ambient;
pub mod arch_diff;
pub mod ast1;
pub mod blast;
pub mod contracts;
pub mod graph;
mod index;
pub mod join_check;
mod lookup;
pub mod names;
mod owners;
pub mod parts;
pub mod places;
pub mod reach;
mod reexports;
pub mod refs;
mod std_names;
mod std_types;
pub mod stubs;
pub mod symbol;
pub mod wire;
pub mod written;

#[cfg(test)]
mod ambient_tests;
#[cfg(test)]
mod arch_diff_tests;
#[cfg(test)]
mod ast1_tests;
#[cfg(test)]
pub(crate) mod graph_tests;
#[cfg(test)]
mod index_tests;
#[cfg(test)]
mod join_check_tests;
#[cfg(test)]
mod lookup_tests;
#[cfg(test)]
mod names_tests;
#[cfg(test)]
mod parts_tests;
#[cfg(test)]
mod reexports_tests;
#[cfg(test)]
mod refs_tests;
#[cfg(test)]
mod std_names_tests;
#[cfg(test)]
mod symbol_tests;
#[cfg(test)]
mod wire_tests;
