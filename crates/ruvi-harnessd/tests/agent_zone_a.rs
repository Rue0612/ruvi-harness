//! `agent/*` end to end: the daemon starts a fake driver (this test binary) in
//! a real Zone A (a sandbox of Ruvi's service), prompts it, forwards its tool asks to
//! the client, cancels a turn and stops it. `harness = false`: the driver uses stdout.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ruvi_harness_sandbox::MCP_SOCKET_NAME;
use ruvi_harnessd::chats::{ChatKey, Chats};
use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

#[path = "agent_zone_a/accepted.rs"]
mod accepted;
#[path = "agent_zone_a/access.rs"]
mod access;
#[path = "agent_zone_a/asks.rs"]
mod asks;
#[path = "agent_zone_a/chat.rs"]
mod chat;
#[path = "agent_zone_a/contracts.rs"]
mod contracts;
#[path = "agent_zone_a/draft.rs"]
mod draft;
#[path = "agent_zone_a/explain.rs"]
mod explain;
#[path = "agent_zone_a/fake_driver.rs"]
mod fake_driver;
#[path = "agent_zone_a/fixed_files.rs"]
mod fixed_files;
#[path = "agent_zone_a/forms.rs"]
mod forms;
#[path = "agent_zone_a/git.rs"]
mod git;
#[path = "agent_zone_a/help.rs"]
mod help;
#[path = "agent_zone_a/home.rs"]
mod home;
#[cfg(target_os = "linux")]
#[path = "agent_zone_a/leave.rs"]
mod leave;
#[path = "agent_zone_a/lost.rs"]
mod lost;
#[path = "agent_zone_a/models.rs"]
mod models;
#[path = "agent_zone_a/opened.rs"]
mod opened;
#[path = "agent_zone_a/organize.rs"]
mod organize;
#[path = "agent_zone_a/plan.rs"]
mod plan;
#[path = "agent_zone_a/plan_left.rs"]
mod plan_left;
#[path = "agent_zone_a/project_chat.rs"]
mod project_chat;
#[path = "agent_zone_a/rules.rs"]
mod rules;
#[cfg(target_os = "linux")]
#[path = "agent_zone_a/ruvi.rs"]
mod ruvi;
#[path = "agent_zone_a/saved_chats.rs"]
mod saved_chats;
#[path = "agent_zone_a/search.rs"]
mod search;
mod service;
#[path = "agent_zone_a/shell.rs"]
mod shell;
#[path = "agent_zone_a/sign_in.rs"]
mod sign_in;
#[path = "agent_zone_a/spend.rs"]
mod spend;
#[path = "agent_zone_a/stop.rs"]
mod stop;
#[path = "agent_zone_a/stream.rs"]
mod stream;
#[path = "agent_zone_a/team.rs"]
mod team;
#[path = "agent_zone_a/team_asks.rs"]
mod team_asks;
#[path = "agent_zone_a/team_clash.rs"]
mod team_clash;
#[path = "agent_zone_a/team_decide.rs"]
mod team_decide;
#[path = "agent_zone_a/team_queue.rs"]
mod team_queue;
#[path = "agent_zone_a/turn_mode.rs"]
mod turn_mode;
#[path = "agent_zone_a/words.rs"]
mod words;
use asks::FakeClient;
use fake_driver::run_fake_driver;
use git::git;

/// Environment variable that turns this binary into the fake driver.
const ROLE_ENV: &str = "RUVI_AGENT_TEST_ROLE";
const DRIVER_ROLE: &str = "zone_driver";
/// Prompt that makes the fake driver wait for `driver/cancel`.
const WAIT_PROMPT: &str = "wait for cancel";
/// Prompt that makes the fake driver emit several kinds of output.
const STREAM_PROMPT: &str = "stream a reply";
/// Prompt that makes the fake driver emit more output than one turn streams.
const FLOOD_PROMPT: &str = "flood the client";
/// Deltas the flood prompt emits, each of [`FLOOD_DELTA_BYTES`].
const FLOOD_DELTAS: usize = 64;
const FLOOD_DELTA_BYTES: usize = 64 * 1024;
/// Prompt that ends the turn without reporting anything.
const SILENT_PROMPT: &str = "say nothing";
/// Prompt that reports usage and then fails the turn.
const FAIL_PROMPT: &str = "spend and fail";
/// How the daemon's explanation prompt starts.
const EXPLAIN_PROMPT_START: &str = "You are explaining one change";
/// Prompt that makes the fake driver ask to run a tool.
const ASK_PROMPT: &str = "ask to run a tool";
/// Where an agent has its login, and what that is.
const LOGIN_TARGET: &str = ".fake/login.json";
const LOGIN_TEXT: &str = "{\"token\":\"user-owned\"}";
/// Time the cancel test waits before cancelling.
const CANCEL_DELAY: Duration = Duration::from_millis(300);
/// Longest the turn after an abandoned one may take.
const STALL_LIMIT: Duration = Duration::from_secs(30);
const BACKEND: &str = "fake";
/// The longest name a directory may have, in bytes.
const LONGEST_NAME: usize = 255;
/// Usage the fake driver reports for an ordinary prompt.
const INPUT_TOKENS: u64 = 3;
const OUTPUT_TOKENS: u64 = 4;
const COST_MICROS: u64 = 5;
const USAGE_TOKENS: u64 = INPUT_TOKENS + OUTPUT_TOKENS;
/// Names a host directory the agent must not see (the main checkout).
const PRIVATE_ENV: &str = "RUVI_AGENT_TEST_PRIVATE";
/// Names git's helper directory, which Zone A must hide.
const GIT_HELPERS_ENV: &str = "RUVI_AGENT_TEST_GIT_HELPERS";

fn main() {
    if std::env::var(ROLE_ENV).as_deref() == Ok(DRIVER_ROLE) {
        if !sign_in::answered() {
            run_fake_driver();
        }
        return;
    }
    if !cfg!(target_os = "linux") {
        println!("skipped agent_zone_a: Zone A needs Linux");
        return;
    }
    if !service::is_there("agent_zone_a") {
        return;
    }
    let fx = Fixture::new();
    project_chat::it_only_reads_and_takes_no_place();
    project_chat::a_conversation_goes_on_until_a_pause();
    project_chat::a_cancel_ends_the_answer();
    project_chat::a_message_may_be_about_one_goal();
    project_chat::without_saved_chats_no_text_stays();
    opened::the_projects_chat_opens_agents();
    opened::an_opened_agent_saves_no_message();
    opened::an_opened_agent_waits_for_a_yes();
    organize::an_agent_puts_the_parts_in_folders();
    unknown_backend_is_an_error(&fx);
    failed_start_leaves_nothing_behind(&fx);
    start_prompt_cancel_and_stop(&fx);
    asks::tool_asks_reach_the_client(&fx);
    shell::there_is_no_shell(&fx);
    chat::an_agent_reads_only_its_own_marks(&fx);
    help::an_agent_asks_ruvis_help(&fx);
    stream::output_streams_before_the_response(&fx);
    stream::a_closed_client_does_not_stall_the_agent(&fx);
    stop::a_stop_does_not_wait_for_the_turn(&fx);
    stop::a_stop_ends_the_running_command(&fx);
    stop::a_running_agents_worktree_stays(&fx);
    stop::a_start_cleans_finished_worktrees();
    spend::a_tripped_spend_cap_refuses_the_next_prompt(&fx);
    spend::each_agent_has_its_own_cap(&fx);
    spend::a_failed_turn_still_counts(&fx);
    spend::a_capped_agent_that_reports_nothing_is_refused(&fx);
    spend::a_soft_warning_is_told_once(&fx);
    spend::a_raised_limit_counts_at_once(&fx);
    explain::explanations_wait_for_the_turn_and_are_cached(&fx);
    words::the_agent_explains_every_node_once(&fx);
    search::another_ai_gets_only_text_and_is_paid_once(&fx);
    turn_mode::a_queued_prompt_does_not_change_the_running_turns_mode(&fx);
    fixed_files::the_agent_cannot_change_a_fixed_file(&fx);
    sign_in::agents_use_the_login_the_harness_keeps(&fx);
    plan::nothing_is_paid_without_a_yes(&fx);
    git::the_agent_reads_only_its_own_git(&fx);
    saved_chats::a_stopped_agent_goes_on_with_its_memory(&fx);
    saved_chats::a_worktree_that_is_gone_is_made_again(&fx);
    saved_chats::a_running_agents_chat_stays(&fx);
    lost::a_lost_conversation_goes_on_after_a_yes();
    models::a_driver_is_asked_for_its_models(&fx);
    models::an_agent_runs_the_model_chosen_for_it(&fx);
    models::another_agent_takes_over(&fx);
    rules::every_conversation_starts_with_the_rules();
    // No name of a project or a home may keep its agents from starting.
    let long = Fixture::at(&"p".repeat(LONGEST_NAME), &"d".repeat(LONGEST_NAME));
    start_prompt_cancel_and_stop(&long);
    saved_chats::a_stopped_agent_goes_on_with_its_memory(&long);
    accepted::accepted_code_reaches_the_other_agent();
    accepted::a_file_that_does_not_fit_is_held();
    accepted::an_agent_starts_from_the_saved_files();
    team::a_team_does_its_plan();
    team::a_team_keeps_its_limits();
    team::a_team_that_cannot_start_says_why();
    team::a_team_goes_on_after_the_daemon_started_again();
    contracts::a_broken_contract_fails_both_sides();
    forms::agents_change_a_contract_between_them();
    forms::a_new_name_waits_for_the_user();
    team_asks::a_call_waits_for_the_user();
    access::a_team_goes_on_with_the_command_the_user_wrote();
    team_queue::two_goals_need_one_file_and_neither_is_lost();
    team_queue::two_tasks_of_a_plan_change_one_file_in_turn();
    team_clash::works_that_fail_together_are_told_and_can_be_fixed();
    draft::a_proposed_plan_waits_for_the_user();
    draft::the_projects_chat_hears_that_its_plan_failed();
    #[cfg(target_os = "linux")]
    {
        leave::a_retire_waits_for_the_turn_and_loses_no_message();
        leave::a_retire_waits_for_the_answer_to_a_question();
        leave::a_restart_now_cuts_what_hangs();
        leave::a_team_goes_on_by_itself_only_after_a_retire();
    }
    println!("agent_zone_a: all 59 checks passed");
}

struct Fixture {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    data: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        Self::at("repo", "data")
    }

    /// With a project and a data directory of these names.
    fn at(repo: &str, data: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join(repo);
        let data = tmp.path().join(data);
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "hi\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        Self {
            _tmp: tmp,
            repo,
            data,
        }
    }

    fn supervisor(&self, command: &Path) -> Supervisor {
        self.supervisor_with(command, &json!({}), &json!({}))
    }

    /// With extra top-level keys and extra keys in the agent's table.
    fn supervisor_with(&self, command: &Path, top: &Value, agent: &Value) -> Supervisor {
        let mut entry = self.agent(command);
        extend(&mut entry, agent);
        let mut table = json!({ "agents": { BACKEND: entry } });
        extend(&mut table, top);
        let (config, problem) = HarnessConfig::from_value(&table);
        assert_eq!(problem, None);
        // Each stands for a day of its own: the tests share this directory,
        // and what one spent must not reach the limits of another.
        let _ = std::fs::remove_file(self.data.join("day-spend.json"));
        Supervisor::with_config(&self.data, config)
            .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")))
    }

    /// The table of an agent that runs `command`.
    fn agent(&self, command: &Path) -> Value {
        let helpers = ruvi_harnessd::shim::git_helper_dir()
            .unwrap()
            .unwrap_or_default();
        json!({
            "kind": "driver",
            "command": [command],
            "env": { ROLE_ENV: DRIVER_ROLE, PRIVATE_ENV: self.repo,
                git::SHARED_GIT_ENV: self.repo.join(".git"), GIT_HELPERS_ENV: helpers },
            "home_writable": [home::WRITABLE_DIR],
        })
    }

    fn worktree_count(&self, sup: &Supervisor) -> usize {
        let res = call(sup, "worktree/list", &json!({ "repoPath": self.repo })).unwrap();
        res["worktrees"].as_array().unwrap().len()
    }
}

/// Adds the keys of `extra` to `object`.
fn extend(object: &mut Value, extra: &Value) {
    object
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
}

fn call(sup: &Supervisor, method: &str, params: &Value) -> Result<Value, String> {
    let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let resp = sup.handle_request(&msg).unwrap();
    match resp.get("error") {
        Some(err) => Err(err["message"].as_str().unwrap_or_default().to_owned()),
        None => Ok(resp["result"].clone()),
    }
}

fn unknown_backend_is_an_error(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let err = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": "nope" }),
    )
    .unwrap_err();
    assert!(err.contains("no agent `nope`"), "{err}");
    println!("test unknown_backend_is_an_error ... ok");
}

fn failed_start_leaves_nothing_behind(fx: &Fixture) {
    let sup = fx.supervisor(Path::new("/nonexistent/driver"));
    let before = fx.worktree_count(&sup);
    let err = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap_err();
    assert_ne!(err, String::new(), "a failed start explains why");
    assert_eq!(fx.worktree_count(&sup), before, "worktree removed");
    let status = call(&sup, "daemon/status", &Value::Null).unwrap();
    assert_eq!(
        status["quotaSnapshot"]["usage"]["active_agents"], 0,
        "{status}"
    );
    // Untracked files go to the worktree too, and what is in them counts.
    let envrc = fx.repo.join(".envrc");
    std::fs::write(&envrc, "export DB_PASSWORD=abc\n").unwrap();
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND });
    let err = call(&sup, "agent/start", &start).unwrap_err();
    assert!(err.contains(".envrc sets DB_PASSWORD"), "{err}");
    std::fs::remove_file(envrc).unwrap();
    println!("test failed_start_leaves_nothing_behind ... ok");
}

fn start_prompt_cancel_and_stop(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let started = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap();
    let id = started["agent"]["id"].as_str().unwrap().to_owned();
    let worktree = PathBuf::from(started["agent"]["worktree"].as_str().unwrap());
    let log = PathBuf::from(started["agent"]["log"].as_str().unwrap());

    let turn = call(
        &sup,
        "agent/prompt",
        &json!({ "repoPath": fx.repo, "id": id, "prompt": "check" }),
    )
    .unwrap();
    let text = turn["text"].as_str().unwrap();
    let canonical = worktree.canonicalize().unwrap();
    assert!(
        text.contains(&format!("cwd={}", canonical.display())),
        "{text}"
    );
    assert!(text.contains("login=missing"), "{text}");
    assert!(text.contains(" home=ok"), "{text}");
    assert!(text.contains("proxy=http://127.0.0.1:"), "{text}");
    assert!(text.contains("host_file=denied"), "{text}");
    // `propose_team` is off by default.
    let tools = ruvi_harnessd::agent_mcp_service::AGENT_TOOLS
        .iter()
        .filter(|tool| **tool != "propose_team")
        .count();
    assert!(
        text.contains(&format!("mcp_tools={tools}")),
        "the agent reaches its MCP socket through the daemon-named bridge: {text}"
    );
    // `git` in Zone A is the shim: it runs in Zone C through shell_git with
    // its real status, refusals exit with the denied status, and git's
    // helper copy is not there to run instead.
    assert!(text.contains("git=true:0"), "{text}");
    let denied = ruvi_harnessd::shim::EXIT_DENIED;
    assert!(text.contains(&format!("git_push=:{denied}")), "{text}");
    assert!(text.contains("git_helper=hidden"), "{text}");
    // `cargo` and `rustc` on CI are rustup's copies in ~/.cargo/bin, which
    // the shim covers: the refused install never reaches the network, and
    // no real toolchain binary runs in Zone A.
    assert!(text.contains(&format!("cargo_install={denied}")), "{text}");
    assert!(text.contains(&format!("rustc={denied}")), "{text}");
    let mcp_socket = log.with_file_name("mcp").join(MCP_SOCKET_NAME);
    assert!(mcp_socket.exists(), "MCP socket on the host while running");
    assert_eq!(turn["proxyKilled"], false);
    // The flight recorder kept the turn the driver reported.
    let key = ChatKey::new(&fx.repo.canonicalize().unwrap(), &id).unwrap();
    let home = Chats::new(&fx.data).stats_home(&key);
    let stats = collective::stats::log::replay(&home, &id).unwrap();
    assert_eq!(
        (stats.stats.input(), stats.stats.output()),
        (INPUT_TOKENS, OUTPUT_TOKENS)
    );
    // The refused `git push` and `cargo install` the fake driver ran.
    assert_eq!(stats.stats.wasted_calls(), 2);

    let prompting = {
        let (sup, repo, id) = (sup.clone(), fx.repo.clone(), id.clone());
        std::thread::spawn(move || {
            let msg = json!({ "jsonrpc": "2.0", "id": 2, "method": "agent/prompt",
                "params": { "repoPath": repo, "id": id, "prompt": WAIT_PROMPT } });
            sup.handle_request(&msg).unwrap()
        })
    };
    std::thread::sleep(CANCEL_DELAY);
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"][0]["state"], "working", "{list}");
    call(
        &sup,
        "agent/cancel",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    let cancelled = prompting.join().unwrap();
    assert_eq!(
        cancelled["result"]["report"]["stop_reason"], "cancelled",
        "{cancelled}"
    );

    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"].as_array().unwrap().len(), 1);
    let agent = &list["agents"][0];
    assert_eq!(
        (&agent["state"], &agent["now"]),
        (&json!("idle"), &Value::Null)
    );
    assert_eq!(agent["task"], "check", "the first message");
    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"], json!([]));
    assert!(!log.exists(), "agent dir removed on stop");
    assert!(!mcp_socket.exists(), "MCP socket removed on stop");
    assert!(worktree.exists(), "the worktree stays for review");
    println!("test start_prompt_cancel_and_stop ... ok");
}

/// Starts an agent and returns its id.
fn start_agent(sup: &Supervisor, fx: &Fixture) -> String {
    let started = call(
        sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap();
    started["agent"]["id"].as_str().unwrap().to_owned()
}
