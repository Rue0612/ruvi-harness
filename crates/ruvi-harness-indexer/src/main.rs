//! `ruvi-harness-indexer`: the confined Rust parser helper of the code
//! cartography (`docs/cartography-design.md` §1, decision 0009).
//!
//! Reads blob bytes on stdin and writes bounded symbol records on stdout,
//! in the frames of [`collective::cartography::wire`]. It reads hostile
//! source, so `ruvi-harnessd` always runs it under `ruvi-harness-sandbox`
//! and validates everything it writes; it never touches the filesystem or
//! the network itself. The daemon never links this crate, so `syn` never
//! enters the daemon.

#![forbid(unsafe_code)]

mod contracts;
mod extract;
mod hash;
mod index;
mod macro_tokens;
mod normalize;
mod parts;
mod pool;
mod precheck;
mod qualname;
mod refs;
mod run;
mod split;
mod stubs;
mod types;
mod values;

#[cfg(test)]
mod calls_tests;
#[cfg(test)]
mod contracts_tests;
#[cfg(test)]
mod extract_tests;
#[cfg(test)]
mod normalize_tests;
#[cfg(test)]
mod parts_tests;
#[cfg(test)]
mod precheck_tests;
#[cfg(test)]
mod refs_tests;
#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod split_tests;
#[cfg(test)]
mod stubs_tests;

use std::process::ExitCode;

use collective::cartography::wire::{CONTRACTS_FLAG, STUBS_FLAG};

const USAGE: &str = "\
ruvi-harness-indexer: confined Rust parser helper for ruvi-harness.

Reads length-prefixed blobs on stdin and writes one length-prefixed JSON
symbol list per blob on stdout. ruvi-harnessd runs it inside its sandbox;
it is not meant to be run by hand.

Usage:
  ruvi-harness-indexer            index blobs from stdin
  ruvi-harness-indexer --stubs    suggest broken bodies for mutation testing
  ruvi-harness-indexer --contracts
                                  say whether code keeps a plan's contracts
  ruvi-harness-indexer --version | --help
";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match (args.next().as_deref(), args.next()) {
        (None, _) => run::run_stdio(run::Mode::Index),
        (Some(STUBS_FLAG), None) => run::run_stdio(run::Mode::Stubs),
        (Some(CONTRACTS_FLAG), None) => run::run_stdio(run::Mode::Contracts),
        (Some("--version"), None) => {
            println!("ruvi-harness-indexer {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        (Some("--help"), None) => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprint!("ruvi-harness-indexer: unexpected arguments\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}
