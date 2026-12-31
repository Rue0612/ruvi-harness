//! Ruvi's service in these tests: it writes down what it is asked, and runs
//! only Git and the parser, which the daemon needs an answer from.

use std::fs;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use ruvi_harnessd::cartography::INDEXER_PROGRAM_NAME;
use ruvi_harnessd::git_reader::GIT_PROGRAM_NAME;
use ruvi_plugin_sdk::services::SandboxRequest;

use super::plain_service;

/// Splits what was asked for in a file.
pub const SPLIT: char = '\0';
/// Goes before the program and before its arguments.
const PROGRAM: &str = "--";
/// A Git that the reader accepts, whatever the computer has.
const GIT_VERSION: &str = "git version 2.99.0";

/// Listens at `socket`, and leaves a file in `asked` for each sandbox.
pub fn serve(socket: &Path, asked: PathBuf) {
    let listener = UnixListener::bind(socket).unwrap();
    let count = AtomicU64::new(0);
    plain_service::serve(listener, move |request| {
        let number = count.fetch_add(1, Ordering::Relaxed).to_string();
        let text = written(request).join(&SPLIT.to_string());
        fs::write(asked.join(number), text).unwrap();
        Ok(answer(request))
    });
}

fn answer(request: &SandboxRequest) -> Command {
    let name = Path::new(&request.program).file_name().unwrap_or_default();
    if name == GIT_PROGRAM_NAME && request.args.last().is_some_and(|arg| arg == "version") {
        let mut version = Command::new("echo");
        version.arg(GIT_VERSION);
        return version;
    }
    if name == GIT_PROGRAM_NAME || name == INDEXER_PROGRAM_NAME {
        return plain_service::plain(request);
    }
    Command::new("false")
}

/// Every part of `request`, each option before its values.
fn written(request: &SandboxRequest) -> Vec<String> {
    let path = |path: &Path| path.to_str().unwrap().to_owned();
    let mut text = Vec::new();
    let mut mounts: Vec<_> = request.mounts.iter().collect();
    mounts.sort_by_key(|mount| &mount.dest);
    for mount in mounts {
        text.push(match (&mount.source, mount.write) {
            (None, _) => "--hide".to_owned(),
            (Some(_), true) => "--mount-writable".to_owned(),
            (Some(_), false) => "--mount".to_owned(),
        });
        text.extend(mount.source.as_deref().map(path));
        text.push(path(&mount.dest));
    }
    text.extend(["--chdir".to_owned(), path(&request.working_dir)]);
    for (name, value) in &request.env {
        text.extend(["--setenv".to_owned(), name.clone(), value.clone()]);
    }
    for (option, paths) in [
        ("--read", &request.read),
        ("--write", &request.write),
        ("--execute", &request.execute),
        ("--listen-local", &request.sockets),
    ] {
        for listed in paths {
            text.extend([option.to_owned(), path(listed)]);
        }
    }
    if request.loopback {
        text.push("--loopback".to_owned());
    }
    if request.terminals {
        text.push("--terminals".to_owned());
    }
    let limits = &request.limits;
    for (option, limit) in [
        ("--rlimit-cpu", limits.cpu_seconds),
        ("--rlimit-fsize", limits.file_bytes),
        ("--rlimit-nofile", limits.open_files),
        ("--rlimit-as", limits.address_space_bytes),
        ("--nice", limits.nice.map(u64::from)),
    ] {
        text.extend(
            limit
                .into_iter()
                .flat_map(|limit| [option.to_owned(), limit.to_string()]),
        );
    }
    text.extend([PROGRAM.to_owned(), request.program.clone()]);
    text.extend(request.args.iter().cloned());
    text
}
