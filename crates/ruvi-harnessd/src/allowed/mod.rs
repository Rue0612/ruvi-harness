//! The commands the user allows the agents of a project to run (decision
//! `0101`, `docs/access-design.md`): what one may be ([`command`]), the files
//! it names ([`files`]) and how they changed ([`change`]), the list of a project ([`store`]) and the tool that
//! shows and runs them ([`tool`]). An agent asks for one with another tool
//! ([`request_tool`]), and its requests wait for the user ([`requests`],
//! decision `0102`).

pub mod change;
pub mod command;
pub mod files;
pub mod request_tool;
pub mod requests;
pub mod store;
pub mod tool;
