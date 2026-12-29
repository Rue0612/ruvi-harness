//! The steps of a sign-in that run at the same time, with a driver and a
//! login that are made up. Nothing is confined here: the test stands for
//! Ruvi's service, and a script for the driver.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use ruvi_plugin_sdk::services::{SERVICES_ENV, SandboxRequest};
use serde_json::json;

use super::*;
use crate::config::HarnessConfig;
use crate::lifetime::Leaving;
use crate::sign_in_start::{SigningIn, StartError};
use crate::supervisor::Supervisor;

#[path = "../tests/plain_service/mod.rs"]
mod plain_service;

const LONGEST: Duration = Duration::from_secs(20);
/// `status` reads the login and writes it again once it may go on. `start`
/// writes a new one.
const PROGRAM: &str = r#"#!/bin/sh
[ "$1" = sign-in ] || exit 0
case "$2" in
  status)
    login=$(cat "$TOOL_DIR/login")
    : > "$HOME"/renewing
    while [ ! -f "$HOME"/go ]; do sleep 0.02; done
    echo "$login, renewed" > "$TOOL_DIR/login" ;;
  start)
    echo new > "$TOOL_DIR/login"
    echo of-new > "$TOOL_DIR/account"
    : > "$HOME"/started
    while [ -f "$HOME"/hold ]; do sleep 0.02; done
    [ ! -f "$HOME"/fails ] || exit 1 ;;
  end)
    rm -f "$TOOL_DIR/login"
    echo '{"account":null}'
    exit 0 ;;
esac
echo '{"account":{"name":"me","plan":null}}'
"#;

/// Where a test runs, in a process of its own.
const PLACE_ENV: &str = "RUVI_TEST_SIGN_IN_PLACE";

/// What the script runs with, for a request of the driver: the login's
/// directory is what is mounted there.
fn script(place: &Path, request: &SandboxRequest) -> std::process::Command {
    let kept = &request.env["TOOL_DIR"];
    let mount = request.mounts.iter().find(|m| m.dest == Path::new(kept));
    let dir = mount.and_then(|m| m.source.as_ref()).unwrap();
    let step = request.args.len() - 2;
    let mut asked = request.clone();
    let script = place.join("script");
    script.to_str().unwrap().clone_into(&mut asked.program);
    asked.args.drain(..step);
    let mut command = plain_service::plain(&asked);
    command.env("TOOL_DIR", dir).env("HOME", place);
    command
}

/// Runs `test`, the one named `name`, in a process that finds this one in the
/// place of Ruvi's service.
fn with_program(name: &str, test: impl FnOnce(&Fixture)) {
    if let Some(place) = std::env::var_os(PLACE_ENV) {
        test(&Fixture::new(PathBuf::from(place)));
        return;
    }
    let place = tempfile::tempdir().unwrap();
    let path = place.path().join("script");
    fs::write(&path, PROGRAM).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let socket = place.path().join("ruvi.sock");
    let folder = place.path().to_path_buf();
    let listener = UnixListener::bind(&socket).unwrap();
    plain_service::serve(listener, move |request| Ok(script(&folder, request)));
    let ran = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("sign_in::race_tests::{name}")])
        .env(SERVICES_ENV, &socket)
        .env(PLACE_ENV, place.path())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(
        ran.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&ran.stderr)
    );
}

struct Fixture {
    place: PathBuf,
    sup: Supervisor,
}

impl Fixture {
    fn new(place: PathBuf) -> Self {
        let table = json!({ "agents": { "tool": {
            "kind": "driver", "command": ["/bin/true"],
            "sites": ["login.example.com"],
        } } });
        let (config, problem) = HarnessConfig::from_value(&table);
        assert_eq!(problem, None);
        let sup = Supervisor::with_config(place.join("data"), config);
        let fx = Self { place, sup };

        let kept = fx.sign_in().kept();
        fs::create_dir_all(&kept).unwrap();
        fs::write(kept.join("login"), "old\n").unwrap();
        fx
    }

    fn sign_in(&self) -> SignIn {
        let mut config = self.sup.agent_config("tool").unwrap();
        let place = json!({
            "name": "Tool", "program": "Tool CLI",
            "dir_env": "TOOL_DIR", "file": "login", "target": ".tool/login",
            "hosts": ["login.example.com"],
        });
        config.sign_in = Some(serde_json::from_value(place).unwrap());
        self.sup.sign_in_of("tool", &config).unwrap()
    }

    fn login(&self) -> String {
        self.kept("login")
    }

    fn kept(&self, file: &str) -> String {
        fs::read_to_string(self.sign_in().kept().join(file)).unwrap()
    }

    /// Whether a login is left anywhere but where it is kept.
    fn is_left(&self) -> bool {
        ["new", "ready"]
            .iter()
            .any(|name| self.sign_in().dir().join(name).exists())
    }

    fn start(&self) -> Result<Account, StartError> {
        self.sign_in()
            .start(&SigningIn::default(), false, &mut |_| {})
    }

    fn put(&self, name: &str) {
        fs::write(self.file(name), "").unwrap();
    }

    fn wait_for(&self, name: &str) {
        let (file, start) = (self.file(name), Instant::now());
        while !file.exists() {
            assert!(start.elapsed() < LONGEST, "no `{name}`");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.place.join(name)
    }
}

#[test]
fn a_renewal_that_ends_late_never_replaces_a_new_login() {
    with_program(
        "a_renewal_that_ends_late_never_replaces_a_new_login",
        |fx| {
            thread::scope(|scope| {
                let renews = scope.spawn(|| fx.sign_in().account());
                fx.wait_for("renewing");
                let starts = scope.spawn(|| fx.start());
                fx.wait_for("started");
                fs::write(fx.file("go"), "").unwrap();
                renews.join().unwrap().unwrap();
                starts.join().unwrap().unwrap();
            });
            assert_eq!(fx.login(), "new\n");
            assert!(!fx.is_left());
        },
    );
}

/// The provider may take an old login back once it gave a new one, so the new
/// one must reach the disk.
#[test]
fn the_daemon_ends_after_a_renewal_that_runs() {
    with_program("the_daemon_ends_after_a_renewal_that_runs", |fx| {
        thread::scope(|scope| {
            // As the thread that renews the login of an agent: no request.
            let renews = scope.spawn(|| fx.sign_in().account());
            fx.wait_for("renewing");
            fx.sup.life.stop();
            let leaves = scope.spawn(|| fx.sup.leave(Leaving::Stopped));
            thread::sleep(Duration::from_millis(500));
            let left = leaves.is_finished();
            fs::write(fx.file("go"), "").unwrap();
            assert!(!left, "the renewal still runs");
            renews.join().unwrap().unwrap();
        });
        assert_eq!(fx.login(), "old, renewed\n");
        assert_eq!(fx.sign_in().account(), Err(SignInError::Leaves));
    });
}

/// The provider may have ended the old login by then.
#[test]
fn a_new_login_is_kept_also_when_the_daemon_ends_first() {
    with_program(
        "a_new_login_is_kept_also_when_the_daemon_ends_first",
        |fx| {
            fx.put("hold");
            thread::scope(|scope| {
                let starts = scope.spawn(|| fx.start());
                fx.wait_for("started");
                fx.sup.life.stop();
                fs::remove_file(fx.file("hold")).unwrap();
                starts.join().unwrap().unwrap();
            });
            fx.put("go");
            // The next daemon, or the one of another project.
            let mut next = fx.sign_in();
            next.life = None;
            next.account().unwrap();
            assert_eq!(fx.login(), "new, renewed\n");
            assert_eq!(fx.kept("account"), "of-new\n");
            assert!(!fx.is_left());
        },
    );
}

/// A daemon that died while it moved the new login, before and after its last
/// file.
#[test]
fn the_next_step_ends_a_move_that_was_cut() {
    with_program("the_next_step_ends_a_move_that_was_cut", |fx| {
        fx.put("go");
        let ready = fx.sign_in().dir().join("ready");
        fs::create_dir(&ready).unwrap();
        fs::write(fx.sign_in().kept().join("account"), "of-new").unwrap();
        fs::write(ready.join("login"), "new\n").unwrap();
        fx.sign_in().account().unwrap();
        assert_eq!(fx.login(), "new, renewed\n");
        assert!(!fx.is_left());

        fs::create_dir(&ready).unwrap();
        fx.sign_in().account().unwrap();
        assert_eq!(fx.login(), "new, renewed, renewed\n");
        assert!(!fx.is_left());
    });
}

#[test]
fn a_login_that_nobody_finished_is_not_left_on_disk() {
    with_program("a_login_that_nobody_finished_is_not_left_on_disk", |fx| {
        fx.put("fails");
        fx.start().unwrap_err();
        assert_eq!(fx.login(), "old\n");
        assert!(!fx.is_left());

        // Of a daemon that died meanwhile.
        fs::create_dir(fx.sign_in().dir().join("new")).unwrap();
        fx.sign_in().end().unwrap();
        assert!(!fx.is_left());
        assert!(!fx.sign_in().kept().join("login").exists());
    });
}

/// Else it would say that nobody is signed in, and the login would come back.
#[test]
fn nobody_signs_out_while_somebody_signs_in() {
    with_program("nobody_signs_out_while_somebody_signs_in", |fx| {
        fx.put("hold");
        thread::scope(|scope| {
            let starts = scope.spawn(|| fx.start());
            fx.wait_for("started");
            let ended = fx.sign_in().end();
            fs::remove_file(fx.file("hold")).unwrap();
            starts.join().unwrap().unwrap();
            let why = ended.unwrap_err().to_string();
            assert!(why.contains("finish or cancel"), "{why}");
        });
        assert_eq!(fx.login(), "new\n");
    });
}

/// The provider's program wrote them, and it isn't trusted.
#[test]
fn directories_and_links_of_the_program_never_stop_a_sign_in() {
    with_program(
        "directories_and_links_of_the_program_never_stop_a_sign_in",
        |fx| {
            let closed = |dir: PathBuf| {
                fs::create_dir_all(dir.join("in")).unwrap();
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
            };
            closed(fx.sign_in().dir().join("new"));
            closed(fx.sign_in().kept().join("account"));
            fx.put("hold");
            thread::scope(|scope| {
                let starts = scope.spawn(|| fx.start());
                fx.wait_for("started");
                let new = fx.sign_in().dir().join("new");
                closed(new.join("closed"));
                std::os::unix::fs::symlink("/etc/passwd", new.join("link")).unwrap();
                fs::remove_file(fx.file("hold")).unwrap();
                starts.join().unwrap().unwrap();
            });
            assert_eq!(fx.login(), "new\n");
            assert_eq!(fx.kept("account"), "of-new\n");
            let kept = fx.sign_in().kept();
            assert!(!kept.join("closed").exists());
            assert!(fs::symlink_metadata(kept.join("link")).is_err());
        },
    );
}
