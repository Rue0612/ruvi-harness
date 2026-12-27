//! The driver keeps the agents' login in a zone of its own, with the real
//! daemon as the trampoline.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::thread;

use ruvi_harnessd::config_backends::BackendConfig;
use ruvi_harnessd::shared::SharedDir;
use ruvi_harnessd::sign_in::{Account, SignIn};
use ruvi_harnessd::sign_in_start::{SigningIn, StartError};
use serde_json::json;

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
print(json.dumps({"open": f"https://login.example.com/?redirect_uri={back}"}), flush=True)
browser, _ = wait.accept()
code = browser.recv(4096).decode().split()[1]
browser.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nsigned in")
browser.close()
with open(os.path.join(os.environ["TOOL_DIR"], "login"), "w") as login:
    login.write(code)
name = "reached the computer" if reached else "me"
print(json.dumps({"account": {"name": name, "plan": None, "endsAt": None}}))
"#;

fn bwrap_works() -> bool {
    let works = std::process::Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|status| status.success());
    let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    assert!(works || !in_ci, "bwrap must work in CI");
    works
}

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
        "egress_hosts": hosts,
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
    if !bwrap_works() {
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
    if !bwrap_works() {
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
    if !bwrap_works() {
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
    let account = sign_in.start(&signing_in, &mut |page| {
        let port = page.split("%3A").last().unwrap();
        let port: u16 = port.split("%2F").next().unwrap().parse().unwrap();
        answered = Some(thread::spawn(move || {
            let mut browser = TcpStream::connect(("127.0.0.1", port)).unwrap();
            browser
                .write_all(b"GET /callback?code=7 HTTP/1.1\r\n\r\n")
                .unwrap();
            let mut text = String::new();
            browser.read_to_string(&mut text).unwrap();
            text
        }));
    });
    let account = account.unwrap();
    assert_eq!(account.name.as_deref(), Some("me"));
    let page = answered.unwrap().join().unwrap();
    assert!(page.ends_with("signed in"), "{page}");
    let login = shared.join("sign-in/agent-tool/kept/login");
    assert_eq!(fs::read_to_string(login).unwrap(), "/callback?code=7");

    let cancelled = sign_in.start(&signing_in, &mut |_| signing_in.cancel());
    assert_eq!(cancelled, Err(StartError::Cancelled));
}

/// The driver only declares the site: the user opens it.
#[test]
fn a_site_the_user_did_not_list_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    let config = config(Path::new("/opt/driver"), tmp.path(), &[]);
    let sign_in = sign_in(tmp.path(), &config);
    let problem = sign_in.account().unwrap_err().to_string();
    assert!(problem.contains(LOGIN_HOST), "{problem}");
    assert!(problem.contains("egress_hosts"), "{problem}");
}
