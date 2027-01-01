//! Memory engine building blocks for Wave 1.3. See `docs/memory-design.md`
//! for the storage, trust, anchor and scoring design these modules implement.

pub mod anchor;
pub mod events;
pub mod format;
pub mod history;
pub mod note;
pub mod proposals;
pub mod provenance;
pub mod quarantine;
pub mod scoring;
pub mod search;
pub mod store;
mod trim;

#[cfg(test)]
mod anchor_tests;
