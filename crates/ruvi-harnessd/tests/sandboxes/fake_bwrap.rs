//! This test binary under the name `bwrap`: it writes down what it was asked,
//! and runs only Git and the parser, which the daemon needs an answer from.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

use ruvi_harness_sandbox::SandboxPolicy;
use ruvi_harnessd::cartography::INDEXER_PROGRAM_NAME;
use ruvi_harnessd::git_reader::GIT_PROGRAM_NAME;

/// Next to the directory of the fake `bwrap`: a file for each sandbox.
pub const ASKED_DIR: &str = "asked";
/// Set for the daemon's side of the test, so a sandbox that inherits its
/// environment shows it.
pub const DAEMON_ENV: &str = "RUVI_SANDBOXES_TEST_DAEMON";
/// Splits what `bwrap` was asked in a file.
pub const SPLIT: char = '\0';
/// A Git that the reader accepts, whatever the computer has.
const GIT_VERSION: &str = "git version 2.99.0";

/// Answers as `bwrap` at `me`.
pub fn run(me: &Path) -> ! {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // The daemon tries which options `bwrap` has.
    if args.last().is_some_and(|last| last == "--version") {
        exit(0);
    }
    write_down(me, &args);
    let mut parts = args.splitn(2, |arg| arg == "--");
    let (options, inside) = (parts.next().unwrap(), parts.next().unwrap());
    let inner = SandboxPolicy::parse_args(inside[2..].to_vec()).unwrap();
    let name = Path::new(&inner.program).file_name().unwrap_or_default();
    if name == GIT_PROGRAM_NAME && inner.args.last().is_some_and(|arg| arg == "version") {
        println!("{GIT_VERSION}");
        exit(0);
    }
    if name != GIT_PROGRAM_NAME && name != INDEXER_PROGRAM_NAME {
        exit(1);
    }
    let after = |option: &str| {
        let at = options.iter().position(|arg| arg == option).unwrap();
        options[at + 1].clone()
    };
    let env: BTreeMap<&OsStr, &OsStr> = options
        .windows(3)
        .filter(|three| three[0] == "--setenv")
        .map(|three| (three[1].as_os_str(), three[2].as_os_str()))
        .collect();
    let error = Command::new(&inner.program)
        .args(&inner.args)
        .current_dir(after("--chdir"))
        .env_clear()
        .envs(env)
        .exec();
    panic!("{}: {error}", inner.program.display());
}

fn write_down(me: &Path, args: &[OsString]) {
    let environment = match std::env::var_os(DAEMON_ENV) {
        Some(_) => "the daemon's",
        None if std::env::vars_os().next().is_none() => "empty",
        None => "its own",
    };
    let started_in = match std::env::current_dir().unwrap() {
        dir if dir == Path::new("/") => dir,
        _ => PathBuf::from("where the daemon is"),
    };
    let mut asked = vec![
        format!("environment of bwrap: {environment}"),
        format!("bwrap starts in: {}", started_in.display()),
    ];
    asked.extend(args.iter().map(|arg| arg.to_str().unwrap().to_owned()));
    let dir = me.parent().unwrap().with_file_name(ASKED_DIR);
    let text = asked.join(&SPLIT.to_string());
    fs::write(dir.join(std::process::id().to_string()), text).unwrap();
}
