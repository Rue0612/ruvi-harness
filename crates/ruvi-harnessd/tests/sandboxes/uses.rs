//! The parts of the daemon that ask for a sandbox, each run as it runs in the
//! daemon, with every option that changes its sandbox.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use ruvi_harness_sandbox::{RunStop, ZoneLauncher};
use ruvi_harnessd::agent_shell_cargo_zone::ZoneCCargo;
use ruvi_harnessd::agent_zone_c::{CommandConsole, CommandLeases, ZoneCCommand};
use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::git_reader::{GitReader, GitReaderSpec, ObjectId};
use ruvi_harnessd::join::{ConfinedMergeFile, IndexerSymbolParser, LineMerger, SymbolParser};
use ruvi_harnessd::sign_in::SignIn;
use ruvi_harnessd::sign_in_start::SigningIn;
use ruvi_harnessd::supervisor::Supervisor;
use ruvi_harnessd::worktrees::AgentGit;
use serde_json::{Value, json};

use super::place::{Place, script};

const LIMIT: Duration = Duration::from_secs(60);
const AGENT: &str = "fake";
const MANIFEST: &str = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

/// An agent with a login of its own, files of the user, and a project with
/// secrets and settings that a hostile agent would like to change.
pub fn agent(place: &Place) {
    let repo = project(place, "agent-project");
    fs::write(repo.join(".env"), "TOKEN=a-long-secret-value\n").unwrap();
    fs::create_dir_all(repo.join("sub")).unwrap();
    fs::write(repo.join("sub/.env.local"), "TOKEN=another-long-secret\n").unwrap();
    fs::create_dir_all(repo.join(".claude")).unwrap();
    fs::write(repo.join(".claude/settings.json"), "{}\n").unwrap();
    git(&repo, &["add", ".claude"]);
    git(&repo, &["commit", "-q", "-m", "settings"]);
    let supervisor = supervisor(place, "agent-data");
    let start = json!({ "repoPath": repo, "backend": AGENT });
    call(&supervisor, "agent/start", &start).unwrap_err();
}

/// A command of an agent: Cargo, with the build directory it keeps.
pub fn command(place: &Place) {
    let dir = place.dir("command");
    let worktree = place.dir("command/worktree");
    fs::write(worktree.join(".env"), "TOKEN=a-long-secret-value\n").unwrap();
    let canary = dir.join("canary.env");
    fs::write(&canary, "TOKEN=canary\n").unwrap();
    let git = AgentGit::new(dir.join("git"));
    fs::create_dir_all(git.zone().dir).unwrap();
    fs::write(git.zone().link, "").unwrap();
    let path_var = std::env::var_os("PATH");
    let zone = ZoneCCommand {
        launcher: ZoneLauncher::new(place.daemon(), path_var.as_deref()),
        leases: Arc::new(NoLimit),
        task_id: "task".to_owned(),
        worktree,
        git,
        console_dir: dir.join("console"),
        canary_env_file: Some(canary),
        path_var,
        seq: AtomicU64::new(0),
        stop: RunStop::default(),
    };
    let cargo = ZoneCCargo {
        zone: Arc::new(zone),
        target_dir: dir.join("target"),
        home: std::env::var_os("HOME").map(PathBuf::from),
        timeout: LIMIT,
        incremental: true,
    };
    cargo.run(&["check".to_owned()]).unwrap();
}

pub fn sign_in(place: &Place) {
    login(place, "sign-in-data").account().unwrap_err();
}

/// The one that listens for the browser's answer.
pub fn sign_in_in_the_browser(place: &Place) {
    login(place, "browser-data")
        .start(&SigningIn::default(), &mut |_| {})
        .unwrap_err();
}

/// The driver started only to say its models.
pub fn model_check(place: &Place) {
    let supervisor = supervisor(place, "model-data");
    call(&supervisor, "model/list", &json!({ "ask": true })).unwrap();
}

pub fn indexer(place: &Place) {
    let parser = IndexerSymbolParser::new(place.daemon()).unwrap();
    let symbols = parser.parse_rust_file("src/lib.rs", b"pub fn answer() {}\n");
    assert!(symbols.unwrap().is_some());
}

/// A changed test of an agent, tried on the old and the new code. Its review
/// reads Git and parses too.
pub fn proofs(place: &Place) {
    let repo = project(place, "proofs-project");
    let test = "#[test]\nfn answers() {\n    assert_eq!(43, 42 + 1);\n}\n";
    let supervisor = supervisor(place, "proofs-data");
    let new = json!({ "repoPath": repo, "agent": AGENT });
    let made = call(&supervisor, "worktree/new", &new).unwrap();
    let worktree = Path::new(made["worktree"]["path"].as_str().unwrap());
    fs::write(worktree.join("src/lib.rs"), test).unwrap();
    let id = &made["worktree"]["id"];
    let review = json!({ "repoPath": repo, "id": id });
    let review = call(&supervisor, "review/prepare", &review).unwrap();
    let ask = json!({
        "repoPath": repo, "id": id, "base": review["base"], "head": review["head"],
    });
    call(&supervisor, "review/proofs", &ask).unwrap();
}

pub fn file_merge(place: &Place) {
    let merger = ConfinedMergeFile::new(place.daemon(), place.dir("merges")).unwrap();
    merger.merge_3way(b"1\n", b"1\n2\n", b"1\n").unwrap();
}

/// Its one-shot programs and the one that stays.
pub fn git_reader(place: &Place) {
    let repo = project(place, "reader-project");
    let (shims, objects) = (place.dir("shims"), repo.join(".git/objects"));
    let spec = GitReaderSpec::new(place.daemon(), shims, objects).unwrap();
    let mut reader = GitReader::open(spec).unwrap();
    let head = ObjectId::parse(&git(&repo, &["rev-parse", "HEAD"])).unwrap();
    let tree = reader.tree_of(head).unwrap();
    assert_eq!(reader.list_tree(tree).unwrap().files.len(), 2);
}

/// Commands without a limit on how many run.
#[derive(Debug)]
struct NoLimit;

impl CommandLeases for NoLimit {
    fn acquire(&self, _task_id: &str) -> Result<u64, String> {
        Ok(1)
    }

    fn release(&self, _lease_id: u64) {}
}

/// A repository with one commit: a crate with no code.
fn project(place: &Place, name: &str) -> PathBuf {
    let repo = place.dir(name);
    git(&repo, &["init", "-q", "-b", "main"]);
    fs::create_dir(repo.join("src")).unwrap();
    fs::write(repo.join("Cargo.toml"), MANIFEST).unwrap();
    fs::write(repo.join("src/lib.rs"), "").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    repo
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A daemon with one agent, whose table sets all that reaches its sandbox.
fn supervisor(place: &Place, data: &str) -> Supervisor {
    let table = json!({ "agents": { AGENT: agent_table(place) } });
    let (config, problem) = HarnessConfig::from_value(&table);
    assert_eq!(problem, None);
    Supervisor::with_config(place.dir(data), config).with_trampoline(place.daemon())
}

fn agent_table(place: &Place) -> Value {
    let files = place.dir("user");
    let settings = files.join("settings.json");
    fs::write(&settings, "{}\n").unwrap();
    let driver = place.dir("driver").join("driver");
    script(&driver, "");
    json!({
        "kind": "driver",
        "command": [driver, "--serve"],
        "egress_hosts": ["login.example.com"],
        "env": { "DRIVER_MODE": "test" },
        "tool_paths": [place.dir("tools")],
        "home_files": [{ "source": settings, "target": ".tool/settings.json" }],
        "home_writable": [".tool/projects"],
    })
}

fn login(place: &Place, data: &str) -> SignIn {
    let mut table = agent_table(place);
    table["sign_in"] = json!({
        "name": "Tool", "program": "Tool CLI", "dir_env": "TOOL_DIR",
        "file": "login", "target": ".tool/login", "hosts": ["login.example.com"],
    });
    let config = serde_json::from_value(table).unwrap();
    SignIn::new(&place.dir(data), AGENT, &config, &place.daemon()).unwrap()
}

fn call(supervisor: &Supervisor, method: &str, params: &Value) -> Result<Value, String> {
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let answer = supervisor.handle_request(&ask).unwrap();
    match answer.get("error") {
        Some(error) => Err(error["message"].to_string()),
        None => Ok(answer["result"].clone()),
    }
}
