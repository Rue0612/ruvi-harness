use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::thread;

use serde_json::{Value, json};

use super::*;

/// Mode of the fake git scripts.
const EXECUTABLE: u32 = 0o755;
/// An exit status no real path through the shim produces by itself.
const COMMAND_STATUS: i32 = 3;

/// Serves one fake `tools/call`: checks the request, then sends an unrelated
/// notification before `reply`, as a server may.
fn serve(reply: Value) -> (UnixStream, thread::JoinHandle<Value>) {
    let (client, server) = UnixStream::pair().unwrap();
    let handle = thread::spawn(move || {
        let mut reader = BufReader::new(server.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut writer = server;
        writeln!(
            writer,
            "{}",
            json!({ "jsonrpc": "2.0", "method": "notifications/progress" })
        )
        .unwrap();
        writeln!(writer, "{reply}").unwrap();
        serde_json::from_str(&line).unwrap()
    });
    (client, handle)
}

fn git_args(args: &[&str]) -> impl Iterator<Item = OsString> {
    args.iter()
        .map(OsString::from)
        .collect::<Vec<_>>()
        .into_iter()
}

/// Only the shimmed names start the shim, whatever directory the agent ran
/// them from; the daemon's own name and look-alikes keep their usual modes.
#[test]
fn only_shimmed_names_start_the_shim() {
    assert_eq!(shim_tool(OsStr::new("git")), Some(TOOL_SHELL_GIT));
    assert_eq!(shim_tool(OsStr::new("/usr/bin/git")), Some(TOOL_SHELL_GIT));
    let cargo = shim_tool(OsStr::new("/home/u/.cargo/bin/cargo"));
    assert_eq!(cargo, Some(crate::agent_shell_cargo::TOOL_SHELL_CARGO));
    for other in [
        "ruvi-harnessd",
        "/usr/bin/ruvi-harnessd",
        "gitk",
        "git-upload-pack",
        "cargo-nextest",
        "",
    ] {
        assert_eq!(shim_tool(OsStr::new(other)), None, "{other}");
    }
}

/// The launch covers exactly the programs the shim answers for: a covered
/// name without a tool would leave the agent with no way to run it, and a
/// tool without its name covered would leave the real binary in Zone A.
#[test]
fn covered_programs_and_shims_agree() {
    let named: Vec<&str> = SHIMS
        .iter()
        .chain(REFUSED)
        .map(|(program, _)| *program)
        .collect();
    assert_eq!(named, SHIMMED_PROGRAMS);
}

/// Every other program rustup installs answers with its fixed line and runs
/// nothing, so no real toolchain binary is left in Zone A; the line names
/// the `cargo` command to use where there is one.
#[test]
fn rust_toolchain_programs_are_refused() {
    for program in [
        "rustc",
        "/usr/bin/rustfmt",
        "rustup",
        "clippy-driver",
        "rust-analyzer",
    ] {
        let line = refusal(OsStr::new(program)).unwrap_or_else(|| panic!("{program}"));
        assert!(line.contains("not available to agents"), "{line}");
        assert_eq!(shim_tool(OsStr::new(program)), None, "{program}");
    }
    assert!(
        refusal(OsStr::new("rustfmt"))
            .unwrap()
            .contains("cargo fmt --check")
    );
    for program in ["git", "cargo", "cargo-nextest"] {
        assert_eq!(refusal(OsStr::new(program)), None, "{program}");
    }
}

/// The shim sends the command as the tool's `args` and returns the text and
/// the exit status from the result's `_meta`, skipping other messages.
#[test]
fn the_shim_calls_the_tool_and_reads_the_status() {
    let reply = json!({ "jsonrpc": "2.0", "id": 1, "result": {
        "content": [{ "type": "text", "text": "M src/lib.rs\nfull output: output_read out-1" }],
        "_meta": { EXIT_CODE_META: COMMAND_STATUS },
    }});
    let (client, server) = serve(reply);
    let answer = call(client, TOOL_SHELL_GIT, git_args(&["status", "--short"])).unwrap();
    let request = server.join().unwrap();
    assert_eq!(request["method"], "tools/call");
    assert_eq!(request["params"]["name"], TOOL_SHELL_GIT);
    assert_eq!(
        request["params"]["arguments"]["args"],
        json!(["status", "--short"])
    );
    assert_eq!(
        answer,
        ShimAnswer {
            text: "M src/lib.rs\nfull output: output_read out-1".to_owned(),
            denied: false,
            exit_code: Some(COMMAND_STATUS),
        }
    );
}

/// A refusal is marked as one, so the shim can print it as an error.
#[test]
fn a_refusal_is_reported_as_denied() {
    let reply = json!({ "jsonrpc": "2.0", "id": 1, "result": {
        "content": [{ "type": "text", "text": "git push is not available" }], "isError": true,
    }});
    let (client, server) = serve(reply);
    let answer = call(client, TOOL_SHELL_GIT, git_args(&["push"])).unwrap();
    server.join().unwrap();
    assert!(answer.denied && answer.exit_code.is_none(), "{answer:?}");
}

/// A JSON-RPC error or a closed connection is an error, never a silent
/// success, and arguments that JSON cannot carry are refused before sending.
#[test]
fn broken_answers_and_arguments_are_errors() {
    let reply = json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32602, "message": "bad" } });
    let (client, server) = serve(reply);
    let err = call(client, TOOL_SHELL_GIT, git_args(&["status"])).unwrap_err();
    server.join().unwrap();
    assert!(err.contains("bad"), "{err}");

    let (client, server) = UnixStream::pair().unwrap();
    drop(server);
    assert!(call(client, TOOL_SHELL_GIT, git_args(&["status"])).is_err());

    let (client, _server) = UnixStream::pair().unwrap();
    let not_utf8 = OsString::from_vec(vec![0xff]);
    let err = call(client, TOOL_SHELL_GIT, vec![not_utf8].into_iter()).unwrap_err();
    assert!(err.contains("UTF-8"), "{err}");
}

/// Output goes where the command's would, with the command's own status; a
/// refusal goes to stderr with the fixed denied status; a missing status
/// (signal or time limit) is the fixed failure status, never success.
#[test]
fn finish_prints_and_returns_the_status() {
    let run = |answer: &ShimAnswer| {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let status = finish(answer, &mut out, &mut err);
        (
            status,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    };
    let ran = ShimAnswer {
        text: "ok\n".to_owned(),
        denied: false,
        exit_code: Some(COMMAND_STATUS),
    };
    assert_eq!(
        run(&ran),
        (COMMAND_STATUS, "ok\n".to_owned(), String::new())
    );
    let denied = ShimAnswer {
        text: "no".to_owned(),
        denied: true,
        exit_code: None,
    };
    assert_eq!(
        run(&denied),
        (EXIT_DENIED, String::new(), "no\n".to_owned())
    );
    let killed = ShimAnswer {
        text: "stopped".to_owned(),
        denied: false,
        exit_code: None,
    };
    assert_eq!(run(&killed).0, EXIT_FAILED);
}

/// Git's helper directory is found by asking git; no git means nothing to
/// hide, and a git that will not name it stops the launch.
#[test]
fn the_helper_dir_comes_from_git() {
    let root = tempfile::tempdir().unwrap();
    let empty = root.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    assert_eq!(git_helper_dir(Some(empty.as_os_str())).unwrap(), None);

    let helpers = root.path().join("git-core");
    fs::create_dir_all(&helpers).unwrap();
    let fake = |dir: &str, body: &str| {
        let bin = root.path().join(dir);
        fs::create_dir_all(&bin).unwrap();
        let git = bin.join("git");
        fs::write(&git, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&git, fs::Permissions::from_mode(EXECUTABLE)).unwrap();
        bin
    };
    let good = fake("good", &format!("echo {}", helpers.display()));
    assert_eq!(
        git_helper_dir(Some(good.as_os_str())).unwrap(),
        Some(helpers)
    );
    let bad = fake("bad", "exit 1");
    assert!(git_helper_dir(Some(bad.as_os_str())).is_err());
}
