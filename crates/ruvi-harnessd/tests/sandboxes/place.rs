//! Where the daemon runs in these tests, and what it asked for there.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harnessd::cartography::find_indexer;
use ruvi_harnessd::git_reader::find_git;

use ruvi_plugin_sdk::services::SERVICES_ENV;

use super::service::{self, SPLIT};

/// Set for the daemon's side of the test, to the directory it all happens in.
pub const DAEMON_ENV: &str = "RUVI_SANDBOXES_TEST_DAEMON";
/// Holds a file for each sandbox.
const ASKED_DIR: &str = "asked";
const SOCKET: &str = "services";

/// The proofs also read Git and parse, which have files of their own.
pub const PROOFS: &str = "proofs";
const RUNS_CARGO: &str = "\n-- cargo";
/// Set when the daemon searches the directory it is in first.
pub const PLANTED_ENV: &str = "RUVI_SANDBOXES_PLANTED";
const RECORD_ENV: &str = "RUVI_SANDBOXES_RECORD";
const BIN_DIR: &str = "bin";
const DAEMON_DIR: &str = "daemon";
const DAEMON_NAME: &str = "ruvi-harnessd";
const HOME_DIR: &str = "home";
/// Where Git says its helpers are. The real place differs between computers,
/// and so would the order of the mounts.
const GIT_HELPERS_DIR: &str = "git-core";
/// The same beginning on every computer: mounts are sorted by it. Not `/tmp`:
/// a command has one of its own, and a real service's data is never there.
const PARENT: &str = "/var/tmp";
/// Length of a shim's name, which is a hash of the project's path.
const SHIM_NAME_LEN: usize = 32;
/// Names with a number or a random part, and what is written for them.
const NAMES: [(&str, &str); 6] = [
    ("agent-project-", "agent-project-N"),
    ("proofs-project-", "proofs-project-N"),
    ("lent-project-", "lent-project-N"),
    ("reader-project-", "reader-project-N"),
    ("merge-", "merge-N"),
    ("fake-", "fake-N"),
];

/// Makes the daemon ask for the sandboxes of one use.
pub type Ask = fn(&Place);

pub struct Place {
    root: PathBuf,
}

/// Starts this binary again as the daemon, with a `$PATH` and a home of its
/// own.
pub fn run_again() {
    let real = Path::new(env!("CARGO_BIN_EXE_ruvi-harnessd"));
    let Some(indexer) = find_indexer(real) else {
        let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
        assert!(!in_ci, "the indexer must be built in CI");
        println!("skipped sandboxes: run `cargo build --workspace` first");
        return;
    };
    let tmp = tempfile::Builder::new()
        .prefix("ruvi-sandboxes-")
        .tempdir_in(PARENT)
        .unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let dirs = [BIN_DIR, DAEMON_DIR, HOME_DIR, ASKED_DIR].map(|name| root.join(name));
    for dir in &dirs {
        fs::create_dir(dir).unwrap();
    }
    let [bin, daemon, home, asked] = dirs;
    let socket = root.join(SOCKET);
    service::serve(&socket, asked);
    let helpers = root.join(GIT_HELPERS_DIR);
    fs::create_dir(&helpers).unwrap();
    let git = format!(
        "if [ \"$1\" = --exec-path ]; then echo '{}'; else exec '{}' \"$@\"; fi",
        helpers.display(),
        system_git().display()
    );
    script(&bin.join("git"), &git);
    script(&bin.join("cargo"), "");
    fs::copy(real, daemon.join(DAEMON_NAME)).unwrap();
    fs::copy(&indexer, daemon.join(indexer.file_name().unwrap())).unwrap();
    let mut daemon = Command::new(std::env::current_exe().unwrap());
    daemon
        .current_dir(&root)
        .env("PATH", &bin)
        .env("HOME", &home)
        .env("TMPDIR", &root)
        .env_remove("XDG_RUNTIME_DIR")
        .env(SERVICES_ENV, &socket)
        .env(DAEMON_ENV, &root);
    let status = daemon.status().unwrap();
    assert!(status.success(), "{status}");
    let here_first = std::env::join_paths([Path::new("."), &bin]).unwrap();
    daemon.env("PATH", here_first).env(PLANTED_ENV, "1");
    let status = daemon.status().unwrap();
    assert!(status.success(), "{status}");
}

/// A program that does `what`.
pub fn script(path: &Path, what: &str) {
    fs::write(path, format!("#!/bin/sh\n{what}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn system_git() -> PathBuf {
    let path_var = std::env::var_os("PATH");
    let git = find_git(path_var.as_deref()).expect("git in PATH");
    git.canonicalize().unwrap()
}

impl Place {
    pub fn here() -> Self {
        Self {
            root: PathBuf::from(std::env::var_os(DAEMON_ENV).unwrap()),
        }
    }

    pub fn daemon(&self) -> PathBuf {
        self.root.join(DAEMON_DIR).join(DAEMON_NAME)
    }

    /// A new directory of this name.
    pub fn dir(&self, name: &str) -> PathBuf {
        let dir = self.root.join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Whether `ask` asks for the sandboxes that are written down for `name`.
    pub fn asks_as_recorded(&self, name: &str, ask: Ask) -> bool {
        self.take();
        ask(self);
        let mut asked = self.take();
        if name == PROOFS {
            asked.retain(|sandbox| sandbox.contains(RUNS_CARGO));
        }
        assert!(!asked.is_empty(), "{name} asked for no sandbox");
        let asked = asked.into_iter().collect::<Vec<_>>().join("\n");
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/sandboxes/recorded")
            .join(format!("{name}.txt"));
        if std::env::var_os(RECORD_ENV).is_some() {
            fs::write(file, asked).unwrap();
            return true;
        }
        let recorded = fs::read_to_string(&file).unwrap_or_default();
        if recorded == asked {
            return true;
        }
        let new = asked.lines().collect::<BTreeSet<_>>();
        let old = recorded.lines().collect::<BTreeSet<_>>();
        for line in old.difference(&new) {
            println!("{name}: - {line}");
        }
        for line in new.difference(&old) {
            println!("{name}: + {line}");
        }
        println!("{name}: now asks for\n{asked}");
        false
    }

    /// Whether a sandbox was asked for since the last time.
    pub fn was_asked(&self) -> bool {
        !self.take().is_empty()
    }

    /// The different sandboxes asked for since the last time, as text.
    fn take(&self) -> BTreeSet<String> {
        let mut asked = BTreeSet::new();
        for file in fs::read_dir(self.root.join(ASKED_DIR)).unwrap() {
            let file = file.unwrap().path();
            asked.insert(self.readable(&fs::read_to_string(&file).unwrap()));
            fs::remove_file(file).unwrap();
        }
        asked
    }

    /// An option on each line, without what differs between two runs or two
    /// computers.
    fn readable(&self, asked: &str) -> String {
        let mut text = String::new();
        for (at, part) in asked.split(SPLIT).enumerate() {
            let part = part.replace(self.root.to_str().unwrap(), "$ROOT");
            let part = part.split('/').map(plain).collect::<Vec<_>>().join("/");
            if at > 0 {
                text.push(if part.starts_with("--") { '\n' } else { ' ' });
            }
            text.push_str(&part.replace('\n', "\\n"));
        }
        text.push('\n');
        text
    }
}

fn plain(name: &str) -> &str {
    if name.len() == SHIM_NAME_LEN && name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return "SHIM";
    }
    NAMES
        .iter()
        .find(|(start, _)| name.starts_with(start))
        .map_or(name, |(_, plain)| plain)
}
