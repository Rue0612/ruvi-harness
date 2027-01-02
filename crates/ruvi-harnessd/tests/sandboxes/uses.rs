//! The parts of the daemon that ask for a sandbox, each run as it runs in the
//! daemon, with every option that changes its sandbox.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, SystemTime};

use ruvi_harness_sandbox::{ExecutionMode, RunStop, Sandboxes};
use ruvi_harnessd::agent_shell_cargo::TurnMode;
use ruvi_harnessd::agent_shell_cargo_zone::ZoneCCargo;
use ruvi_harnessd::agent_shell_git::ZoneCGit;
use ruvi_harnessd::agent_zone_c::{Caller, CommandConsole, CommandLeases, ZoneCCommand};
use ruvi_harnessd::allowed::requests::{AccessRequests, Who};
use ruvi_harnessd::allowed::store::AllowedCommands;
use ruvi_harnessd::allowed::tool::{AllowedCommandTool, AllowedIn, ZoneCAllowed};
use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::config_backends::BackendConfig;
use ruvi_harnessd::config_tools::{InstalledTool, ToolRight};
use ruvi_harnessd::git_reader::{GitReader, GitReaderSpec, ObjectId};
use ruvi_harnessd::join::{ConfinedMergeFile, IndexerSymbolParser, LineMerger, SymbolParser};
use ruvi_harnessd::line::Waiter;
use ruvi_harnessd::quotas::LeaseKind;
use ruvi_harnessd::shared::SharedDir;
use ruvi_harnessd::sign_in::SignIn;
use ruvi_harnessd::sign_in_start::SigningIn;
use ruvi_harnessd::supervisor::Supervisor;
use ruvi_harnessd::tool_plugins::{ToolPlugins, ZoneCTools};
use ruvi_harnessd::worktrees::AgentGit;
use serde_json::{Value, json};

use super::place::{Place, script};

const LIMIT: Duration = Duration::from_secs(60);
const AGENT: &str = "fake";
const DRIVER_URL: &str = "https://example.com/driver";
const MANIFEST: &str = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

/// An agent with a login of its own and a project with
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
    let cargo = ZoneCCargo {
        zone: Arc::new(console(place, "command")),
        target_dir: place.dir("command").join("target"),
        home: std::env::var_os("HOME").map(PathBuf::from),
        timeout: LIMIT,
        incremental: true,
    };
    cargo.run(&["check".to_owned()]).unwrap();
}

/// A command that the user allowed, with a file it names. It has the home of
/// Cargo, and otherwise only what a plain command has.
pub fn allowed_command(place: &Place) {
    let zone = Arc::new(console(place, "allowed"));
    script(&zone.worktree.join("gen.sh"), "");
    let store = AllowedCommands::new(&place.dir("allowed/data"));
    let root = PathBuf::from("/project");
    let project = AllowedIn {
        store: store.clone(),
        requests: AccessRequests::default(),
        who: Who {
            root: root.clone(),
            agent: "claude-1".to_owned(),
        },
        worktree: zone.worktree.clone(),
        asks: Arc::new(Nobody),
    };
    store
        .allow(&root, "./gen.sh --all", &zone.worktree, SystemTime::now())
        .unwrap();
    let runner = ZoneCAllowed {
        zone,
        home: std::env::var_os("HOME").map(PathBuf::from),
    };
    let mode = Arc::new(TurnMode::default());
    mode.set(ExecutionMode::Build);
    AllowedCommandTool::new(project, Box::new(runner), mode)
        .execute(&json!({ "command": "./gen.sh --all" }))
        .unwrap();
}

/// A tool that the user added, with all that one can be allowed.
pub fn added_tool(place: &Place) {
    open_tool(place, "tool", &[ToolRight::Terminal, ToolRight::RunProject]);
}

pub fn added_tool_without_rights(place: &Place) {
    open_tool(place, "bare-tool", &[]);
}

/// The tool only starts: it says nothing, so its call gets no answer.
fn open_tool(place: &Place, name: &str, rights: &[ToolRight]) {
    let program = place.dir(&format!("{name}/program")).join("tool");
    script(&program, "");
    let cargo = ZoneCCargo {
        zone: Arc::new(console(place, name)),
        target_dir: place.dir(name).join("target"),
        home: std::env::var_os("HOME").map(PathBuf::from),
        timeout: LIMIT,
        incremental: true,
    };
    let tool = InstalledTool {
        name: "tool".to_owned(),
        definition: Value::Null,
        program,
        rights: rights.to_vec(),
        idle: LIMIT,
    };
    let mode = Arc::new(TurnMode::default());
    mode.set(ExecutionMode::Build);
    let tools = ToolPlugins::new(vec![tool], Box::new(ZoneCTools(cargo)), mode);
    let answer = tools.call("tool", &Value::Null).unwrap();
    assert!(answer.unwrap_err().contains("gave no answer"));
}

/// What a tool draws in: the look of the user's terminal, and no project.
pub fn picture(place: &Place) {
    let program = place.dir("picture/program").join("tool");
    script(&program, "");
    let home = place.dir("picture/home");
    for dir in [".config/alacritty", ".local/share/fonts", ".ssh"] {
        fs::create_dir_all(home.join(dir)).unwrap();
    }
    let zone = console(place, "picture");
    let drawn = zone.draw(&program, Some(&home), "x", &RunStop::default());
    drawn.unwrap();
}

/// Every other command: Git, searches and edits of files get nothing kept and
/// no home.
pub fn plain_command(place: &Place) {
    let git = ZoneCGit {
        zone: Arc::new(console(place, "plain")),
    };
    git.run(&["status".to_owned()]).unwrap();
}

fn console(place: &Place, name: &str) -> ZoneCCommand {
    let dir = place.dir(name);
    let worktree = place.dir(&format!("{name}/worktree"));
    fs::write(worktree.join(".env"), "TOKEN=a-long-secret-value\n").unwrap();
    let canary = dir.join("canary.env");
    fs::write(&canary, "TOKEN=canary\n").unwrap();
    let git = AgentGit::new(dir.join("git"));
    fs::create_dir_all(git.zone().dir).unwrap();
    fs::write(git.zone().link, "").unwrap();
    let path_var = std::env::var_os("PATH");
    ZoneCCommand {
        sandboxes: Sandboxes::new(place.daemon()),
        leases: Arc::new(NoLimit),
        task_id: "task".to_owned(),
        worktree,
        git,
        console_dir: dir.join("console"),
        canary_env_file: Some(canary),
        path_var,
        seq: AtomicU64::new(0),
        stop: RunStop::default(),
        caller: Caller::Review,
    }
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

/// The driver started only to say what is left of the user's plan.
pub fn plan_check(place: &Place) {
    let supervisor = supervisor(place, "plan-data");
    call(&supervisor, "plan/left", &Value::Null).unwrap();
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
    read_with(place, &repo, repo.join(".git/objects"), None);
}

/// The copy of a project borrows the project's objects.
pub fn git_reader_of_a_copy(place: &Place) {
    let repo = project(place, "lent-project");
    let own = place.dir("copy-objects");
    read_with(place, &repo, own, Some(repo.join(".git/objects")));
}

fn read_with(place: &Place, repo: &Path, objects: PathBuf, lender: Option<PathBuf>) {
    let mut spec = GitReaderSpec::new(place.daemon(), place.dir("shims"), objects).unwrap();
    spec.lenders = lender.into_iter().collect();
    let mut reader = GitReader::open(spec).unwrap();
    let head = ObjectId::parse(&git(repo, &["rev-parse", "HEAD"])).unwrap();
    let tree = reader.tree_of(head).unwrap();
    assert_eq!(reader.list_tree(tree).unwrap().files.len(), 2);
}

/// The daemon runs only programs of the computer: not a `git` next to
/// the program that Ruvi installed for a driver, though that comes first in
/// what the driver searches.
pub fn never_by_an_installed_program(place: &Place) {
    let sidecars = install_driver(place);
    let programs = place.dir(&format!("plugin-programs/ruvi-harness/{AGENT}/bin"));
    fs::write(
        programs.join("../installed.toml"),
        "executable = \"tool\"\n",
    )
    .unwrap();
    let ran = programs.join("ran");
    plant(&programs, &ran);

    let agent = json!({ "kind": "driver", "url": DRIVER_URL, "version": "1" });
    let config = config_of(&agent);
    let supervisor = supervisor_of(place, "installed-data", config).with_sidecars_dir(sidecars);
    let repo = project(place, "installed-project");
    let start = json!({ "repoPath": repo, "backend": AGENT });
    call(&supervisor, "agent/start", &start).unwrap_err();
    assert!(!ran.exists(), "agent");
    call(&supervisor, "model/list", &json!({ "ask": true })).unwrap();
    assert!(!ran.exists(), "model check");
    let mut config = login_config(place);
    config.program_dir = Some(programs);
    let sign_in = login_with(place, "login-data", &config);
    sign_in.account().unwrap_err();
    assert!(!ran.exists(), "sign-in");
}

/// Nor one in the directory that the daemon is in, when its `PATH` names that
/// directory as `.`.
pub fn never_from_where_it_is(place: &Place) {
    let here = std::env::current_dir().unwrap();
    let ran = here.join("ran");
    plant(&here, &ran);
    let supervisor = supervisor(place, "planted-data");
    let repo = project(place, "planted-project");
    let start = json!({ "repoPath": repo, "backend": AGENT });
    call(&supervisor, "agent/start", &start).unwrap_err();
    assert!(!ran.exists());
    assert!(place.was_asked(), "the agent got as far as its sandbox");
}

/// Puts programs that the daemon uses in `dir`, which leave `ran` if they run.
fn plant(dir: &Path, ran: &Path) {
    for name in ["git", "date"] {
        script(&dir.join(name), &format!(": > '{}'", ran.display()));
    }
}

/// A driver as Ruvi installs it, and where all of them are.
fn install_driver(place: &Place) -> PathBuf {
    let driver = format!("plugin-sidecars/ruvi-harness/{AGENT}");
    script(&place.dir(&format!("{driver}/bin")).join("driver"), "");
    let source = place.dir(&format!("{driver}/source"));
    fs::write(source.join("ruvi-sidecar.toml"), "[driver]\n").unwrap();
    let installed = format!("url = \"{DRIVER_URL}\"\nexecutable = \"driver\"\n");
    fs::write(place.dir(&driver).join("installed.toml"), installed).unwrap();
    place.dir("plugin-sidecars")
}

/// Commands without a limit on how many run.
#[derive(Debug)]
struct NoLimit;

impl CommandLeases for NoLimit {
    fn wait(
        &self,
        kind: LeaseKind,
        (task_id, _): (&str, bool),
        _who: &dyn Waiter,
    ) -> Result<u64, String> {
        self.acquire(kind, task_id)
    }

    fn acquire(&self, _kind: LeaseKind, _task_id: &str) -> Result<u64, String> {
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
    supervisor_of(place, data, config_of(&agent_table(place)))
}

fn supervisor_of(place: &Place, data: &str, config: HarnessConfig) -> Supervisor {
    Supervisor::with_config(place.dir(data), config).with_own_program(place.daemon())
}

fn config_of(agent: &Value) -> HarnessConfig {
    let table = json!({ "agents": { AGENT: agent } });
    let (config, problem) = HarnessConfig::from_value(&table);
    assert_eq!(problem, None);
    config
}

fn agent_table(place: &Place) -> Value {
    let driver = place.dir("driver").join("driver");
    script(&driver, "");
    json!({
        "kind": "driver",
        "command": [driver, "--serve"],
        "sites": ["login.example.com"],
        "env": { "DRIVER_MODE": "test" },
        "home_writable": [".tool/projects"],
    })
}

fn login(place: &Place, data: &str) -> SignIn {
    login_with(place, data, &login_config(place))
}

fn login_with(place: &Place, data: &str, config: &BackendConfig) -> SignIn {
    let data = place.dir(data);
    let shared = SharedDir::new(&data.join("shared"));
    SignIn::new(&shared, &data, AGENT, config, &place.daemon()).unwrap()
}

fn login_config(place: &Place) -> BackendConfig {
    let mut table = agent_table(place);
    table["sign_in"] = json!({
        "name": "Tool", "program": "Tool CLI", "dir_env": "TOOL_DIR",
        "file": "login", "target": ".tool/login", "hosts": ["login.example.com"],
    });
    serde_json::from_value(table).unwrap()
}

fn call(supervisor: &Supervisor, method: &str, params: &Value) -> Result<Value, String> {
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let answer = supervisor.handle_request(&ask).unwrap();
    match answer.get("error") {
        Some(error) => Err(error["message"].to_string()),
        None => Ok(answer["result"].clone()),
    }
}

/// Nothing changes here, so nobody is asked.
struct Nobody;

impl ruvi_harnessd::allowed::request_tool::AskAccess for Nobody {
    fn ask(&self, _: collective::team::Call) {}
}
