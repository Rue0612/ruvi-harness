//! The provider's program keeps the agents' login in a zone of its own, with
//! the real daemon as the trampoline.
#![cfg(target_os = "linux")]

use std::ffi::OsString;
use std::path::Path;

use ruvi_harnessd::sign_in::{SignIn, SignInStep};

const DAEMON: &str = env!("CARGO_BIN_EXE_ruvi-harnessd");
const DIR_ENV: &str = "LOGIN_DIR";
/// Renews the login as a real one does, by replacing the file, and says if it
/// could read or write a file of the user.
const RENEW: &str = "echo new > \"$LOGIN_DIR/tmp\" && mv \"$LOGIN_DIR/tmp\" \"$LOGIN_DIR/login\"; \
    if cat \"$0\" >/dev/null 2>&1; then echo read; fi; \
    if echo x 2>/dev/null >> \"$0\"; then echo wrote; fi; echo done";

fn bwrap_works() -> bool {
    let works = std::process::Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|status| status.success());
    let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    assert!(works || !in_ci, "bwrap must work in CI");
    works
}

#[test]
fn the_program_renews_the_login_and_sees_nothing_else() {
    if !bwrap_works() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let users = tmp.path().join("users-file");
    std::fs::write(&users, "mine").unwrap();
    let sign_in = SignIn::new(&tmp.path().join("data"), "claude");
    let args = [
        OsString::from("-c"),
        OsString::from(RENEW),
        users.clone().into_os_string(),
    ];
    let step = SignInStep {
        program: Path::new("/bin/sh"),
        args: &args,
        hosts: &[],
        dir_env: DIR_ENV,
    };
    for _ in 0..2 {
        let outcome = sign_in.run(&step, Path::new(DAEMON)).unwrap();
        let stderr = String::from_utf8_lossy(&outcome.stderr);
        assert_eq!(
            String::from_utf8_lossy(&outcome.stdout),
            "done\n",
            "{stderr}"
        );
        assert_eq!(outcome.exit_code, Some(0), "{stderr}");
    }
    let login = std::fs::read_to_string(sign_in.kept().join("login")).unwrap();
    assert_eq!(login, "new\n");
    assert_eq!(std::fs::read_to_string(&users).unwrap(), "mine");
}
