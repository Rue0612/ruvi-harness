//! The commands the user allows the agents of a project to run (decision
//! `0101`, `docs/access-design.md`): what one may be ([`command`]), the files
//! it names ([`files`]), the list of a project ([`store`]) and the tool that
//! shows and runs them ([`tool`]).

pub mod command;
pub mod files;
pub mod store;
pub mod tool;
