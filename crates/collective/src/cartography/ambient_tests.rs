//! Tests for the names that reach outside the program.

use super::ambient::{Ambient, ambient_use};
use super::refs::Import;

fn path(text: &str) -> Vec<String> {
    text.split("::").map(str::to_owned).collect()
}

fn import(alias: &str, from: &str) -> Import {
    Import {
        scope: String::new(),
        alias: alias.to_owned(),
        path: path(from),
    }
}

fn found(name: &str, imports: &[Import], unresolved: bool) -> Option<Ambient> {
    ambient_use(&path(name), imports.iter(), Some("app"), unresolved)
}

#[test]
fn names_are_found_through_full_paths_and_imports() {
    // Verifies that a rename, a module import and a glob do not hide a name.
    assert_eq!(
        found("std::process::Command::new", &[], true),
        Some(Ambient::Process)
    );
    assert_eq!(
        found(
            "Cmd::new",
            &[import("Cmd", "tokio::process::Command")],
            true
        ),
        Some(Ambient::Process)
    );
    assert_eq!(
        found("fs::remove_file", &[import("fs", "std::fs")], true),
        Some(Ambient::FileWrite)
    );
    assert_eq!(
        found("TcpStream::connect", &[import("", "std::net")], true),
        Some(Ambient::Network)
    );
    assert_eq!(
        found("std::os::unix::net::UnixStream::connect", &[], true),
        Some(Ambient::Network)
    );
}

#[test]
fn a_name_imported_inside_a_function_is_found_by_its_end() {
    // Verifies that hiding the `use` in the function body does not work.
    assert_eq!(found("Command::new", &[], true), Some(Ambient::Process));
    assert_eq!(found("env::var", &[], true), Some(Ambient::Environment));
    assert_eq!(found("File::create", &[], true), Some(Ambient::FileWrite));
}

#[test]
fn other_names_stay_quiet() {
    // Verifies no signal for reads, for another crate's `Command`, for the
    // tree's own symbols and for a bare common word.
    assert_eq!(found("std::fs::read_to_string", &[], true), None);
    assert_eq!(found("File::open", &[], true), None);
    assert_eq!(
        found("Command::new", &[import("Command", "clap::Command")], true),
        None
    );
    assert_eq!(found("Command::new", &[], false), None);
    assert_eq!(found("write", &[], true), None);
}
