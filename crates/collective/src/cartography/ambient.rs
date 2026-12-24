//! Names that reach outside the program: processes, the network, file
//! writes and environment variables. A review marks a function that starts
//! to use one.
//!
//! By name only, so this is a hint and never a guard: a wrapper in another
//! crate or a macro body is not seen. The sandbox is the guard.

use super::names::path_key;
use super::refs::Import;

/// What a name gives access to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ambient {
    /// Starts another program.
    Process,
    /// Opens or listens on a socket.
    Network,
    /// Creates, changes or removes files.
    FileWrite,
    /// Reads or changes environment variables.
    Environment,
}

/// Crates whose modules below have the same names.
const ROOTS: &[&str] = &["std", "tokio", "async_std"];

/// The watched names, below a crate of [`ROOTS`].
const NAMES: &[(&[&str], Ambient)] = &[
    (&["process", "Command"], Ambient::Process),
    (&["net", "TcpListener"], Ambient::Network),
    (&["net", "TcpStream"], Ambient::Network),
    (&["net", "UdpSocket"], Ambient::Network),
    (&["net", "UnixListener"], Ambient::Network),
    (&["net", "UnixStream"], Ambient::Network),
    (&["net", "UnixDatagram"], Ambient::Network),
    (&["os", "unix", "net"], Ambient::Network),
    (&["fs", "write"], Ambient::FileWrite),
    (&["fs", "copy"], Ambient::FileWrite),
    (&["fs", "rename"], Ambient::FileWrite),
    (&["fs", "hard_link"], Ambient::FileWrite),
    (&["fs", "create_dir"], Ambient::FileWrite),
    (&["fs", "create_dir_all"], Ambient::FileWrite),
    (&["fs", "remove_file"], Ambient::FileWrite),
    (&["fs", "remove_dir"], Ambient::FileWrite),
    (&["fs", "remove_dir_all"], Ambient::FileWrite),
    (&["fs", "set_permissions"], Ambient::FileWrite),
    (&["fs", "OpenOptions"], Ambient::FileWrite),
    (&["fs", "File", "create"], Ambient::FileWrite),
    (&["fs", "File", "create_new"], Ambient::FileWrite),
    (&["fs", "File", "options"], Ambient::FileWrite),
    (&["os", "unix", "fs", "symlink"], Ambient::FileWrite),
    (&["env", "var"], Ambient::Environment),
    (&["env", "var_os"], Ambient::Environment),
    (&["env", "vars"], Ambient::Environment),
    (&["env", "vars_os"], Ambient::Environment),
    (&["env", "set_var"], Ambient::Environment),
    (&["env", "remove_var"], Ambient::Environment),
];

/// What `key` gives access to, `imports` being the `use` items visible from
/// where it is written and `unresolved` whether the tree has no such symbol.
#[must_use]
pub fn ambient_use<'a>(
    key: &[String],
    imports: impl Iterator<Item = &'a Import>,
    own_crate: Option<&str>,
    unresolved: bool,
) -> Option<Ambient> {
    let mut globs = Vec::new();
    for import in imports {
        if import.is_glob() {
            globs.push(import);
        } else if key.first() == Some(&import.alias) {
            return full_name(&joined(import, own_crate, &key[1..]));
        }
    }
    full_name(key)
        .or_else(|| {
            globs
                .into_iter()
                .find_map(|glob| full_name(&joined(glob, own_crate, key)))
        })
        .or_else(|| unresolved.then(|| tail(key)).flatten())
}

/// Checks `key` against pre-expanded visible imports without cloning segments.
#[must_use]
pub(crate) fn ambient_with_expanded<'a, 'b>(
    key: &[&'a str],
    named_path: Option<&'b [&'a str]>,
    mut glob_paths: impl Iterator<Item = &'b [&'a str]>,
    unresolved: bool,
    scratch: &mut Vec<&'a str>,
) -> Option<Ambient> {
    if let Some(import_path) = named_path {
        join_strs(import_path, key.get(1..).unwrap_or_default(), scratch);
        return full_name(scratch);
    }
    full_name(key)
        .or_else(|| {
            glob_paths.find_map(|glob_path| {
                join_strs(glob_path, key, scratch);
                full_name(scratch)
            })
        })
        .or_else(|| unresolved.then(|| tail(key)).flatten())
}

/// Concatenates `prefix` and `rest` as borrowed slices into `out`.
pub(crate) fn join_strs<'a>(prefix: &[&'a str], rest: &[&'a str], out: &mut Vec<&'a str>) {
    out.clear();
    out.extend_from_slice(prefix);
    out.extend_from_slice(rest);
}

/// An import's path followed by the rest of the name.
fn joined(import: &Import, own_crate: Option<&str>, rest: &[String]) -> Vec<String> {
    let mut path = path_key(&import.path, own_crate);
    path.extend(rest.iter().cloned());
    path
}

/// A name written from its crate's root.
fn full_name<S: AsRef<str>>(path: &[S]) -> Option<Ambient> {
    let (root, rest) = path.split_first()?;
    if !ROOTS.contains(&root.as_ref()) {
        return None;
    }
    find(|name| starts_with(rest, name))
}

/// A name with no import in sight. The index has no `use` from inside a
/// function, so the end of a watched name counts: two segments of it
/// (`fs::write`), or its type (`Command`). One lower-case segment is too
/// common.
fn tail<S: AsRef<str>>(path: &[S]) -> Option<Ambient> {
    find(|name| {
        (0..name.len()).any(|from| {
            let end = &name[from..];
            let telling = end.len() > 1 || end[0].starts_with(char::is_uppercase);
            telling && starts_with(path, end)
        })
    })
}

fn find(matches: impl Fn(&[&str]) -> bool) -> Option<Ambient> {
    NAMES
        .iter()
        .find(|(name, _)| matches(name))
        .map(|(_, ambient)| *ambient)
}

fn starts_with<S: AsRef<str>>(path: &[S], name: &[&str]) -> bool {
    path.len() >= name.len() && path.iter().zip(name).all(|(a, b)| a.as_ref() == *b)
}
