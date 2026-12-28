//! The whole way, with the real programs: Ruvi in a terminal starts the
//! daemon in its sandbox, an agent starts in a smaller one, edits a file and
//! runs a command in another. Stand-ins: the agent's driver, which is this test
//! binary, and `cargo`, a script. `harness = false`: it uses stdout.
//!
//! Needs the `ruvi` that `scripts/with-ruvi-service.sh` builds.

#[cfg(target_os = "linux")]
#[path = "inside_ruvi/driver.rs"]
mod driver;
#[cfg(target_os = "linux")]
#[path = "inside_ruvi/user.rs"]
mod user;

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("skipped inside_ruvi: Ruvi's services need Linux");
}

#[cfg(target_os = "linux")]
fn main() {
    if std::env::var_os(driver::ROLE_ENV).is_some() {
        driver::run();
        return;
    }
    let Some(ruvi) = std::env::var_os(user::RUVI_ENV) else {
        let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
        assert!(!in_ci, "the script must name Ruvi in CI");
        println!("skipped inside_ruvi: no Ruvi to test in");
        return;
    };
    an_agent_edits_a_file_and_runs_a_command(&ruvi);
    println!("inside_ruvi: all is well");
}

#[cfg(target_os = "linux")]
fn an_agent_edits_a_file_and_runs_a_command(ruvi: &std::ffi::OsStr) {
    use driver::{COMMAND_FILE, COMMAND_TEXT, EDITED_FILE, EDITED_TEXT};

    let user = user::User::new(ruvi);
    let mut screen = user.open();
    screen.types(&format!(":Harness start {}\r", user::AGENT));
    let worktree = screen.waits("the agent starts", || user.worktree());
    let id = worktree.file_name().unwrap().to_str().unwrap().to_owned();
    screen.waits_for_word("started");

    screen.types(&format!(":Harness prompt {id} go\r"));
    let edited = worktree.join(EDITED_FILE);
    screen.waits("the agent edits a file", || {
        let text = std::fs::read_to_string(&edited).ok()?;
        (text == EDITED_TEXT).then_some(())
    });

    let written = worktree.join(COMMAND_FILE);
    screen.waits("the command runs", || {
        let text = std::fs::read_to_string(&written).ok()?;
        (text == COMMAND_TEXT).then_some(())
    });

    // The agent has its own copy: the project is as it was.
    let project = std::fs::read_to_string(user.project().join(EDITED_FILE)).unwrap();
    assert_eq!(project, user::FIRST_TEXT);
    assert!(!user.project().join(COMMAND_FILE).exists());
}
