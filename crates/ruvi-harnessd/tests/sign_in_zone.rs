//! The driver keeps the agents' login in a zone of its own, with the real
//! daemon as the relay.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::config_agents::AgentConfig;
use ruvi_harnessd::config_backends::BackendConfig;
use ruvi_harnessd::shared::SharedDir;
use ruvi_harnessd::sign_in::{Account, SignIn};
use ruvi_harnessd::sign_in_start::{SigningIn, StartError};
use ruvi_harnessd::supervisor::Supervisor;
use ruvi_harnessd::trusted_config::HARNESS_PLUGIN_NAME;
use serde_json::json;

mod service;

const DAEMON: &str = env!("CARGO_BIN_EXE_ruvi-harnessd");
const LOGIN_HOST: &str = "login.example.com";
/// A driver whose login is the file `login`. `status` renews it as a real one
/// does, by replacing the file, and names what it could do to the user's file.
const DRIVER: &str = r#"#!/bin/sh
[ "$1" = sign-in ] || exit 9
cd "$TOOL_DIR" || exit 8
seen=""
if cat "$USERS_FILE" >/dev/null 2>&1; then seen="read"; fi
if echo x 2>/dev/null >> "$USERS_FILE"; then seen="$seen wrote"; fi
case "$2" in
  status)
    if [ ! -f login ]; then echo '{"account":null}'; exit; fi
    echo renewed > tmp && mv tmp login
    printf '{"account":{"name":"me%s","plan":"max","endsAt":null}}\n' "$seen" ;;
  end) rm login; echo '{"account":null}' ;;
esac
"#;

/// A sign-in in the browser: the program listens on a port of its own, and the
/// login is what the browser brings. It also tries a port of the computer.
const BROWSER_DRIVER: &str = r#"#!/usr/bin/env python3
import json, os, socket, sys, urllib.parse
assert sys.argv[1:] == ["sign-in", "start"]
outside = socket.socket()
reached = outside.connect_ex(("127.0.0.1", int(os.environ["OUTSIDE_PORT"]))) == 0
wait = socket.create_server(("127.0.0.1", 0))
back = urllib.parse.quote(f"http://localhost:{wait.getsockname()[1]}/callback", safe="")
print(json.dumps({"open": f"https://login.example.com/?redirect_uri={back}&state=s%2B1"}), flush=True)
browser, _ = wait.accept()
code = browser.recv(4096).decode().split()[1]
browser.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nsigned in")
browser.close()
with open(os.path.join(os.environ["TOOL_DIR"], "login"), "w") as login:
    login.write(code)
name = "reached the computer" if reached else "me"
print(json.dumps({"account": {"name": name, "plan": None, "endsAt": None}}))
"#;

/// The sign-in of a service that keeps its own things apart from the login.
fn sign_in(home: &Path, config: &BackendConfig) -> SignIn {
    let shared = SharedDir::new(&home.join("shared"));
    let data = home.join("project");
    SignIn::new(&shared, &data, "tool", config, Path::new(DAEMON)).unwrap()
}

fn config(driver: &Path, users: &Path, hosts: &[&str]) -> BackendConfig {
    serde_json::from_value(json!({
        "kind": "driver",
        "command": [driver],
        "sites": hosts,
        "env": { "USERS_FILE": users },
        "sign_in": {
            "name": "Tool", "program": "Tool CLI",
            "dir_env": "TOOL_DIR", "file": "login", "target": ".tool/login",
            "hosts": [LOGIN_HOST],
        },
    }))
    .unwrap()
}

#[test]
fn the_driver_renews_the_login_and_sees_nothing_else() {
    if !service::is_there("sign_in_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (bin, shared) = (tmp.path().join("bin"), tmp.path().join("shared"));
    fs::create_dir(&bin).unwrap();
    let (driver, users) = (bin.join("driver"), tmp.path().join("users-file"));
    fs::write(&driver, DRIVER).unwrap();
    fs::set_permissions(&driver, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&users, "mine").unwrap();

    let config = config(&driver, &users, &[LOGIN_HOST]);
    config.validate("tool").unwrap();
    let sign_in = sign_in(tmp.path(), &config);
    assert_eq!(sign_in.account(), Ok(None));
    let login = shared.join("sign-in/agent-tool/kept/login");
    fs::write(&login, "old").unwrap();
    let account = Account {
        name: Some("me".to_owned()),
        plan: Some("max".to_owned()),
        ends_at: None,
    };
    assert_eq!(sign_in.account(), Ok(Some(account)));
    assert_eq!(fs::read_to_string(&login).unwrap(), "renewed\n");
    assert_eq!(sign_in.end(), Ok(()));
    assert!(!login.exists());
    assert_eq!(fs::read_to_string(&users).unwrap(), "mine");
}

/// The program Ruvi installed runs in the zone, before the user's own copy.
#[test]
fn the_driver_finds_the_program_that_ruvi_installed() {
    if !service::is_there("sign_in_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (bin, programs) = (tmp.path().join("bin"), tmp.path().join("programs"));
    let write = |dir: &Path, name: &str, text: &str| {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(name), text).unwrap();
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    };
    // `id` stands for the provider's program: the system has one too.
    write(&bin, "driver", "#!/bin/sh\nexec id\n");
    let answer = r#"{"account":{"name":"ruvi's copy","plan":null,"endsAt":null}}"#;
    let program = format!("#!/bin/sh\ncat <<'END'\n{answer}\nEND\n");
    write(&programs, "id", &program);

    let mut config = config(&bin.join("driver"), tmp.path(), &[LOGIN_HOST]);
    config.program_dir = Some(programs);
    let sign_in = sign_in(tmp.path(), &config);
    let account = sign_in.account().unwrap().unwrap();
    assert_eq!(account.name.as_deref(), Some("ruvi's copy"));
}

/// The browser's answer comes in, and nothing else of the computer's network
/// is shared.
#[test]
fn the_user_signs_in_with_the_browser() {
    if !service::is_there("sign_in_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (bin, shared) = (tmp.path().join("bin"), tmp.path().join("shared"));
    fs::create_dir(&bin).unwrap();
    let driver = bin.join("driver");
    fs::write(&driver, BROWSER_DRIVER).unwrap();
    fs::set_permissions(&driver, fs::Permissions::from_mode(0o755)).unwrap();
    let outside = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = config(&driver, tmp.path(), &[LOGIN_HOST]);
    let port = outside.local_addr().unwrap().port();
    config
        .env
        .insert("OUTSIDE_PORT".to_owned(), port.to_string());
    let sign_in = sign_in(tmp.path(), &config);

    let signing_in = SigningIn::default();
    let mut answered = None;
    let account = sign_in.start(&signing_in, false, &mut |page| {
        let port = page.split("%3A").last().unwrap();
        let port: u16 = port.split("%2F").next().unwrap().parse().unwrap();
        answered = Some(thread::spawn(move || {
            // Another page of the browser comes first.
            ask(port, "/callback?code=evil&state=other");
            ask(port, "/callback?code=7&state=s%2B1")
        }));
    });
    let account = account.unwrap();
    assert_eq!(account.name.as_deref(), Some("me"));
    let page = answered.unwrap().join().unwrap();
    assert!(page.starts_with("HTTP/1.1 200 "), "{page}");
    let login = shared.join("sign-in/agent-tool/kept/login");
    assert_eq!(
        fs::read_to_string(login).unwrap(),
        "/callback?code=7&state=s%2B1"
    );

    let cancelled = sign_in.start(&signing_in, false, &mut |_| signing_in.cancel());
    assert_eq!(cancelled, Err(StartError::Cancelled));
}

/// What the user's browser gets at `port`.
fn ask(port: u16, target: &str) -> String {
    let mut browser = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let head = format!("GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n");
    browser.write_all(head.as_bytes()).unwrap();
    let mut text = String::new();
    browser.read_to_string(&mut text).unwrap();
    text
}

/// The driver only declares the site: the user opens it.
#[test]
fn a_site_the_user_did_not_list_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    let config = config(Path::new("/opt/driver"), tmp.path(), &[]);
    let sign_in = sign_in(tmp.path(), &config);
    let started = sign_in.start(&SigningIn::default(), false, &mut |_| {});
    let Err(StartError::Failed(problem)) = started else {
        panic!("{started:?}");
    };
    assert!(problem.contains(LOGIN_HOST), "{problem}");
    assert!(problem.contains("`sites = "), "{problem}");
}

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn blocked_probe_on_agent_a_does_not_delay_agent_b() {
    if !service::is_there("sign_in_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (bin, data) = (tmp.path().join("bin"), tmp.path().join("data"));
    fs::create_dir(&bin).unwrap();
    let driver_a = bin.join("driver-a");
    let driver_b = bin.join("driver-b");
    write_executable(
        &driver_a,
        r#"#!/bin/sh
touch "$TOOL_DIR/entered"
i=0
while [ ! -f "$TOOL_DIR/release" ] && [ "$i" -lt 100 ]; do
  sleep 0.05
  i=$((i + 1))
done
echo '{"account":{"name":"alpha","plan":null,"endsAt":null}}'
"#,
    );
    write_executable(
        &driver_b,
        "#!/bin/sh\necho '{\"account\":{\"name\":\"beta\",\"plan\":null,\"endsAt\":null}}'\n",
    );

    let shared = SharedDir::new(&tmp.path().join("shared"));
    let cfg_a = config(&driver_a, tmp.path(), &[LOGIN_HOST]);
    let cfg_b = config(&driver_b, tmp.path(), &[LOGIN_HOST]);
    let sign_in_a = SignIn::new(&shared, &data, "alpha", &cfg_a, Path::new(DAEMON)).unwrap();
    let sign_in_b = SignIn::new(&shared, &data, "beta", &cfg_b, Path::new(DAEMON)).unwrap();

    thread::scope(|scope| {
        let handle = scope.spawn(|| sign_in_a.account());
        let entered = sign_in_a.kept().join("entered");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !entered.exists() {
            assert!(Instant::now() < deadline, "agent A probe did not start");
            thread::sleep(Duration::from_millis(20));
        }

        let b_account = sign_in_b.account().unwrap().unwrap();
        assert_eq!(b_account.name.as_deref(), Some("beta"));

        fs::write(sign_in_a.kept().join("release"), "go").unwrap();
        let a_account = handle.join().unwrap().unwrap().unwrap();
        assert_eq!(a_account.name.as_deref(), Some("alpha"));
    });
}

#[test]
fn concurrent_probes_for_same_agent_serialize() {
    if !service::is_there("sign_in_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (bin, data) = (tmp.path().join("bin"), tmp.path().join("data"));
    fs::create_dir(&bin).unwrap();
    let driver = bin.join("driver");
    write_executable(
        &driver,
        r#"#!/bin/sh
mkdir "$TOOL_DIR/in-flight" || exit 11
sleep 0.15
rmdir "$TOOL_DIR/in-flight"
echo '{"account":{"name":"serial","plan":null,"endsAt":null}}'
"#,
    );

    let shared = SharedDir::new(&tmp.path().join("shared"));
    let cfg = config(&driver, tmp.path(), &[LOGIN_HOST]);
    let sign_in = SignIn::new(&shared, &data, "serial", &cfg, Path::new(DAEMON)).unwrap();

    thread::scope(|scope| {
        let first = scope.spawn(|| sign_in.account());
        let second = scope.spawn(|| sign_in.account());
        assert_eq!(
            first.join().unwrap().unwrap().unwrap().name.as_deref(),
            Some("serial")
        );
        assert_eq!(
            second.join().unwrap().unwrap().unwrap().name.as_deref(),
            Some("serial")
        );
    });
}

#[test]
fn sign_in_list_probes_agents_in_parallel_and_preserves_order() {
    if !service::is_there("sign_in_zone") {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let sidecars = tmp.path().join("sidecars");
    let mut harness_config = HarnessConfig::default();

    for id in ["gamma", "alpha", "beta"] {
        let dir = sidecars.join(HARNESS_PLUGIN_NAME).join(id);
        fs::create_dir_all(dir.join("source")).unwrap();
        fs::create_dir_all(dir.join("bin")).unwrap();
        let url = format!("https://example.invalid/{id}");
        fs::write(
            dir.join("installed.toml"),
            format!("url = \"{url}\"\nexecutable = \"driver\"\n"),
        )
        .unwrap();
        fs::write(
            dir.join("source/ruvi-sidecar.toml"),
            format!(
                "[driver.sign_in]\n\
                 name = \"{id}\"\n\
                 program = \"{id} CLI\"\n\
                 dir_env = \"TOOL_DIR\"\n\
                 file = \"login\"\n\
                 target = \".tool/login\"\n\
                 hosts = [\"{LOGIN_HOST}\"]\n"
            ),
        )
        .unwrap();
        write_executable(
            &dir.join("bin/driver"),
            &format!(
                "#!/bin/sh\nsleep 0.4\necho '{{\"account\":{{\"name\":\"{id}\",\"plan\":null,\"endsAt\":null}}}}'\n"
            ),
        );
        let agent: AgentConfig = serde_json::from_value(json!({
            "kind": "driver",
            "url": url,
            "version": "0.1",
            "sites": [LOGIN_HOST],
        }))
        .unwrap();
        harness_config.agents.insert(id.to_owned(), agent);
    }

    let supervisor = Supervisor::with_config(tmp.path().join("data"), harness_config)
        .with_sidecars_dir(sidecars)
        .with_own_program(PathBuf::from(DAEMON));

    let start = Instant::now();
    let reply = supervisor
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "sign_in/list",
            "params": {},
        }))
        .unwrap();
    let elapsed = start.elapsed();

    assert!(
        elapsed < Duration::from_millis(1000),
        "expected parallel sign_in/list (<1000ms for three 400ms probes), got {elapsed:?}"
    );
    let sign_ins = reply["result"]["signIns"].as_array().unwrap();
    let ids: Vec<&str> = sign_ins
        .iter()
        .map(|entry| entry["agent"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["alpha", "beta", "gamma"]);
    let names: Vec<&str> = sign_ins
        .iter()
        .map(|entry| entry["account"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["alpha", "beta", "gamma"]);
}
