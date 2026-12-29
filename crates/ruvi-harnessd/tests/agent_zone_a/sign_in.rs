//! The login the harness keeps for its agents: the driver makes and renews
//! it, and the agents only read it.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use ruvi_harnessd::peer::PeerAsk;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::fixed_files::{install, supervisor};
use super::home::WRITABLE_DIR;
use super::{BACKEND, DRIVER_ROLE, Fixture, LOGIN_TARGET, LOGIN_TEXT, ROLE_ENV, call, start_agent};

/// First argument of the driver's sign-in steps.
const COMMAND: &str = "sign-in";
const DIR_ENV: &str = "FAKE_CONFIG_DIR";
const LOGIN_FILE: &str = "login.json";
const NAME: &str = "someone@example.com";
/// The provider no longer takes the login of a turn with this prompt.
pub const ENDED_PROMPT: &str = "ended login";

/// The page and the code of a sign-in with a pasted code.
const PAGE: &str = "https://tool.example/code";
const CODE: &str = "4/pasted-code";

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
    if step == "start-code" {
        println!("{}", json!({ "open": PAGE }));
        let mut code = String::new();
        std::io::stdin().read_line(&mut code).unwrap();
        assert_eq!(code, format!("{CODE}\n"));
        fs::write(&login, LOGIN_TEXT).unwrap();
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
             target = \"{LOGIN_TARGET}\"\npaste_code = true\n"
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

    // Signing in with the code that the page shows, sent while it waits.
    let paste = json!({ "jsonrpc": "2.0", "id": 1, "method": "sign_in/start",
        "params": { "agent": BACKEND, "paste": true } });
    let mut window = Paster {
        sup: &sup,
        pages: 0,
    };
    let answer = sup.handle_request_with(&paste, Some(&mut window)).unwrap();
    assert_eq!(answer["result"]["account"]["name"], NAME, "{answer}");
    assert_eq!(window.pages, 1);
    assert_eq!(fs::read_to_string(&kept).unwrap(), LOGIN_TEXT);
    println!("test agents_use_the_login_the_harness_keeps ... ok");
}

/// The window of a sign-in: it sends the code once the page is there.
struct Paster<'a> {
    sup: &'a Supervisor,
    pages: usize,
}

impl PeerAsk for Paster<'_> {
    fn ask(&mut self, _method: &str, _params: &Value, _timeout: Duration) -> Option<Value> {
        None
    }

    fn notify(&mut self, _method: &str, params: &Value) {
        assert_eq!(params["url"], PAGE);
        self.pages += 1;
        let code = json!({ "agent": BACKEND, "code": CODE });
        call(self.sup, "sign_in/code", &code).unwrap();
    }
}
