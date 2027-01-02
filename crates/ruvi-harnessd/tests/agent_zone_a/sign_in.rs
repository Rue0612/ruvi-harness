//! The login the harness keeps for its agents: the driver makes and renews
//! it, and the agents only read it.

use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::fixed_files::{install, supervisor};
use super::home::WRITABLE_DIR;
use super::plan_left;
use super::{BACKEND, DRIVER_ROLE, Fixture, LOGIN_TARGET, LOGIN_TEXT, ROLE_ENV, call, start_agent};

/// First argument of the driver's sign-in steps.
const COMMAND: &str = "sign-in";
const DIR_ENV: &str = "FAKE_CONFIG_DIR";
const LOGIN_FILE: &str = "login.json";
const NAME: &str = "someone@example.com";
/// The provider no longer takes the login of a turn with this prompt.
pub const ENDED_PROMPT: &str = "ended login";

/// The driver's side: whether this process was asked for a sign-in step,
/// which it then does. A login that exists is renewed by replacing its file.
pub fn answered() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [command, step] = args.as_slice() else {
        return false;
    };
    if command != COMMAND {
        return false;
    }
    let dir = PathBuf::from(std::env::var_os(DIR_ENV).unwrap());
    let login = dir.join(LOGIN_FILE);
    if step == "end" {
        fs::remove_file(&login).unwrap();
    }
    let account = login.exists().then(|| {
        fs::write(dir.join("new"), LOGIN_TEXT).unwrap();
        fs::rename(dir.join("new"), &login).unwrap();
        json!({ "name": NAME, "plan": "max", "endsAt": null })
    });
    println!("{}", json!({ "account": account }));
    true
}

pub fn agents_use_the_login_the_harness_keeps(fx: &Fixture) {
    let tmp = tempfile::tempdir().unwrap();
    install(
        tmp.path(),
        &format!(
            "[driver]\nenv = {{ {ROLE_ENV} = \"{DRIVER_ROLE}\" }}\n\
             home_writable = [\"{WRITABLE_DIR}\"]\n\
             [driver.sign_in]\nname = \"Tool\"\nprogram = \"Tool CLI\"\ndir_env = \"{DIR_ENV}\"\nfile = \"{LOGIN_FILE}\"\n\
             target = \"{LOGIN_TARGET}\"\n"
        ),
    );
    let sup = supervisor(fx, tmp.path());
    let agent = json!({ "agent": BACKEND });
    let nobody = json!({ "account": null });
    assert_eq!(call(&sup, "sign_in/status", &agent), Ok(nobody.clone()));
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND });
    let refused = call(&sup, "agent/start", &start).unwrap_err();
    assert!(refused.contains("is not signed in"), "{refused}");

    let kept = fx.data.join("sign-in/agent-fake/kept").join(LOGIN_FILE);
    fs::write(&kept, "about to end").unwrap();
    let id = start_agent(&sup, fx);
    let check = json!({ "repoPath": fx.repo, "id": id, "prompt": "check" });
    let seen = call(&sup, "agent/prompt", &check).unwrap()["text"].to_string();
    // Renewed as the agent started, and only to read.
    assert!(seen.contains("login=ok login_write=denied"), "{seen}");
    let account: Value = json!({ "name": NAME, "plan": "max", "endsAt": null });
    let status = call(&sup, "sign_in/status", &agent);
    assert_eq!(status, Ok(json!({ "account": account })));
    plan_left::is_asked_with_the_login(&sup);
    let ended = json!({ "repoPath": fx.repo, "id": id, "prompt": ENDED_PROMPT });
    let refused = call(&sup, "agent/prompt", &ended).unwrap_err();
    assert!(refused.contains("the sign-in of agent"), "{refused}");
    // The agent waits for the login: it did not stop.
    let seen = call(&sup, "agent/prompt", &check).unwrap()["text"].to_string();
    assert!(seen.contains("login=ok"), "{seen}");
    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    assert_eq!(call(&sup, "sign_in/end", &agent), Ok(nobody));
    assert!(!kept.exists());
    plan_left::is_gone_with_the_login(&sup);
    println!("test agents_use_the_login_the_harness_keeps ... ok");
}
